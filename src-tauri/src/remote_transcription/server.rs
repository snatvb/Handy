//! Serves this machine's model to other devices over the T3 Code speech
//! protocol, so a Handy client cannot tell it from a T3 server.

use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdTcpListener};
use std::sync::{Arc, Mutex, RwLock};

use std::thread;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use log::{error, info, warn};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;

use super::protocol::{self, HandyStatus, TranscribeResponse, HANDY_SERVER, MAX_BODY_BYTES};
use crate::managers::model::ModelManager;
use crate::managers::transcription::TranscriptionManager;
use crate::settings::get_settings;

pub const PORT: u16 = 4777;
const BIND_ATTEMPTS: u32 = 10;
const BIND_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Whether the server runs, and the token it accepts. The token is read on
/// every request, so changing it never restarts the listener.
#[derive(Default)]
pub struct ServerState {
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
    token: Arc<RwLock<String>>,
    error: Mutex<Option<String>>,
}

#[derive(Serialize, Type)]
pub struct ServerInfo {
    pub running: bool,
    pub port: u16,
    pub host: String,
    pub token: String,
    pub error: Option<String>,
}

#[derive(Clone)]
struct Context {
    app: AppHandle,
    token: Arc<RwLock<String>>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
    message: String,
}

/// Starts or stops the server to match the settings. Serving needs the local
/// model, so it stays off while this machine transcribes remotely.
pub fn sync(app: &AppHandle) {
    let settings = get_settings(app);
    let server = &settings.transcription_server;
    let wanted =
        server.enabled && !server.token.is_empty() && !settings.remote_transcription.enabled;
    let state = app.state::<ServerState>();
    *state.token.write().unwrap_or_else(|e| e.into_inner()) = server.token.clone();

    let mut shutdown = state.shutdown.lock().unwrap_or_else(|e| e.into_inner());
    let mut last_error = state.error.lock().unwrap_or_else(|e| e.into_inner());
    if !wanted {
        *last_error = None;
        if let Some(stop) = shutdown.take() {
            let _ = stop.send(());
            info!("Transcription server stopped");
        }
        return;
    }
    if shutdown.is_some() {
        return;
    }
    match start(app.clone(), Arc::clone(&state.token)) {
        Ok(stop) => {
            *shutdown = Some(stop);
            *last_error = None;
        }
        Err(e) => {
            error!("Transcription server failed to start: {e:#}");
            *last_error = Some(e.to_string());
        }
    }
}

pub fn info(app: &AppHandle) -> ServerInfo {
    let state = app.state::<ServerState>();
    let running = state
        .shutdown
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    let error = state
        .error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    ServerInfo {
        running,
        port: PORT,
        host: host_name(),
        token: get_settings(app).transcription_server.token,
        error,
    }
}

pub fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("No randomness for a token: {e}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A server stopped a moment ago may still hold the port while it shuts down.
fn bind() -> std::io::Result<StdTcpListener> {
    let address = SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT));
    let mut attempt = 1;
    loop {
        match StdTcpListener::bind(address) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < BIND_ATTEMPTS => {
                attempt += 1;
                thread::sleep(BIND_RETRY_DELAY);
            }
            result => return result,
        }
    }
}

fn start(app: AppHandle, token: Arc<RwLock<String>>) -> anyhow::Result<oneshot::Sender<()>> {
    let listener = bind()?;
    listener.set_nonblocking(true)?;
    let context = Context {
        app: app.clone(),
        token,
    };
    let router = Router::new()
        .route(protocol::STATUS_PATH, get(status))
        .route(protocol::TRANSCRIBE_PATH, post(transcribe))
        .route_layer(middleware::from_fn_with_state(
            context.clone(),
            require_token,
        ))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(context);
    let (stop, stopped) = oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(listener) => listener,
            Err(e) => {
                mark_failed(&app, format!("Could not listen: {e}"));
                return;
            }
        };
        info!("Transcription server listening on port {PORT}");
        let served = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await;
        if let Err(e) = served {
            mark_failed(&app, format!("Stopped with an error: {e}"));
        }
    });
    Ok(stop)
}

fn mark_failed(app: &AppHandle, message: String) {
    error!("Transcription server: {message}");
    let state = app.state::<ServerState>();
    state
        .shutdown
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    *state.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
}

async fn require_token(State(context): State<Context>, request: Request, next: Next) -> Response {
    match authorize(&context, request.headers()) {
        Some(denied) => denied,
        None => next.run(request).await,
    }
}

async fn status(State(context): State<Context>) -> Response {
    let model = current_model_name(&context.app);
    Json(HandyStatus {
        server: HANDY_SERVER.to_string(),
        model,
    })
    .into_response()
}

async fn transcribe(State(context): State<Context>, body: Bytes) -> Response {
    if crate::tray::dictation_in_progress(&context.app) {
        return failure(
            StatusCode::CONFLICT,
            "speech_busy",
            "This computer is dictating right now".to_string(),
        );
    }
    let (options, samples) = match protocol::decode(&body) {
        Ok(decoded) => decoded,
        Err(e) => return failure(StatusCode::BAD_REQUEST, "invalid_audio", e.to_string()),
    };
    let app = context.app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        app.state::<Arc<TranscriptionManager>>()
            .transcribe_for_client(
                samples,
                options.speech_language,
                options.speech_translate_to_english,
            )
    })
    .await;
    match result {
        Ok(Ok(text)) => Json(TranscribeResponse { text }).into_response(),
        Ok(Err(e)) => {
            warn!("Served transcription failed: {e:#}");
            failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "speech_unavailable",
                e.to_string(),
            )
        }
        Err(e) => failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            e.to_string(),
        ),
    }
}

fn authorize(context: &Context, headers: &HeaderMap) -> Option<Response> {
    let expected = context
        .token
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let presented = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if !expected.is_empty() && same_secret(presented, &expected) {
        return None;
    }
    Some(failure(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Missing or wrong access token".to_string(),
    ))
}

/// Compares in time independent of where the strings first differ, so the
/// token can't be guessed byte by byte from response times.
fn same_secret(presented: &str, expected: &str) -> bool {
    let (presented, expected) = (presented.as_bytes(), expected.as_bytes());
    presented.len() == expected.len()
        && presented
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn failure(status: StatusCode, error: &str, message: String) -> Response {
    (status, Json(ErrorBody { error, message })).into_response()
}

fn current_model_name(app: &AppHandle) -> Option<String> {
    let tm = app.state::<Arc<TranscriptionManager>>();
    let model_id = tm
        .get_current_model()
        .unwrap_or_else(|| get_settings(app).selected_model);
    if model_id.is_empty() {
        return None;
    }
    let name = app
        .state::<Arc<ModelManager>>()
        .get_model_info(&model_id)
        .map(|model| model.name)
        .unwrap_or(model_id);
    Some(name)
}

#[cfg(windows)]
fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".to_string())
}

#[cfg(not(windows))]
fn host_name() -> String {
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_secret_needs_an_exact_match() {
        assert!(same_secret("abc123", "abc123"));
        assert!(!same_secret("abc124", "abc123"));
        assert!(!same_secret("abc", "abc123"));
    }

    #[test]
    fn new_tokens_are_long_and_distinct() {
        let first = new_token().unwrap();
        assert_eq!(first.len(), 48);
        assert_ne!(first, new_token().unwrap());
    }
}
