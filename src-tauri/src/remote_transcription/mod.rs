//! Transcription on another machine: the client that sends recordings to a
//! Handy or T3 Code server, and the server Handy runs for other devices.

pub mod protocol;
pub mod server;

use std::future::Future;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use specta::Type;

use crate::llm_client::{report_reqwest_error, shared_client};
use crate::settings::RemoteTranscription;
use protocol::{
    HandyStatus, SpeechOptions, TranscribeResponse, HANDY_SERVER, MAX_SAMPLES, SAMPLE_RATE,
    STATUS_PATH, TRANSCRIBE_PATH,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const ERROR_BODY_LIMIT: usize = 300;

/// What a remote run is asked to do, read from Handy's settings.
pub struct RemoteRequest<'a> {
    pub language: &'a str,
    pub translate_to_english: bool,
}

/// Who answered at the configured address.
#[derive(Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerCheck {
    Handy { model: Option<String> },
    T3Code,
    Unauthorized,
    Unreachable { error: String },
}

/// Transcribes 16 kHz mono `audio` on the configured server. Blocks the
/// calling thread until the server answers.
pub fn transcribe(
    remote: &RemoteTranscription,
    request: RemoteRequest<'_>,
    audio: &[f32],
) -> Result<String> {
    if audio.len() > MAX_SAMPLES {
        return Err(anyhow!(
            "The recording is {:.0}s long; the transcription server accepts at most {}s",
            audio.len() as f64 / SAMPLE_RATE as f64,
            MAX_SAMPLES / SAMPLE_RATE
        ));
    }
    let url = endpoint(&remote.url, TRANSCRIBE_PATH)?;
    // Handy applies its own dictionary and filler-word removal afterwards, so
    // the server only recognises.
    let body = protocol::encode(
        &SpeechOptions {
            speech_language: request.language.to_string(),
            speech_translate_to_english: request.translate_to_english,
            speech_custom_words: Vec::new(),
            speech_remove_filler_words: false,
            speech_silence_filtering: true,
        },
        audio,
    )?;
    let token = remote.token.trim().to_string();
    block_on_own_thread(post(&url, &token, body))
}

/// Asks the server at `url` who it is, without sending audio.
pub async fn check(url: &str, token: &str) -> ServerCheck {
    let url = match endpoint(url, STATUS_PATH) {
        Ok(url) => url,
        Err(e) => {
            return ServerCheck::Unreachable {
                error: e.to_string(),
            }
        }
    };
    let client = match shared_client(&url) {
        Ok(client) => client,
        Err(error) => return ServerCheck::Unreachable { error },
    };
    let mut request = client.get(&url).timeout(CHECK_TIMEOUT);
    if !token.trim().is_empty() {
        request = request.bearer_auth(token.trim());
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => {
            return ServerCheck::Unreachable {
                error: report_reqwest_error("Server check failed", &e),
            }
        }
    };
    let status = response.status();
    if matches!(status.as_u16(), 401 | 403) {
        return ServerCheck::Unauthorized;
    }
    if !status.is_success() {
        return ServerCheck::Unreachable {
            error: format!("The server answered {status}"),
        };
    }
    match response.json::<HandyStatus>().await {
        Ok(handy) if handy.server == HANDY_SERVER => ServerCheck::Handy { model: handy.model },
        _ => ServerCheck::T3Code,
    }
}

/// The async HTTP client must not run on a thread already inside the async
/// runtime, which transcription callers often are.
fn block_on_own_thread<T: Send>(future: impl Future<Output = Result<T>> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| tauri::async_runtime::block_on(future))
            .join()
            .map_err(|_| anyhow!("The transcription request thread panicked"))?
    })
}

fn endpoint(base: &str, path: &str) -> Result<String> {
    let base = base.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(base).context("The server address is not a URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(anyhow!(
            "The server address must start with http:// or https://"
        ));
    }
    Ok(format!("{base}{path}"))
}

async fn post(url: &str, token: &str, body: Vec<u8>) -> Result<String> {
    let client = shared_client(url).map_err(|e| anyhow!(e))?;
    let mut request = client
        .post(url)
        .timeout(REQUEST_TIMEOUT)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(body);
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|e| anyhow!(report_reqwest_error("Remote transcription failed", &e)))?;
    let status = response.status();
    if !status.is_success() {
        let detail = response.text().await.unwrap_or_default();
        return Err(anyhow!(
            "The transcription server answered {status}: {}",
            truncate(&detail, ERROR_BODY_LIMIT)
        ));
    }
    let parsed: TranscribeResponse = response.json().await.map_err(|e| {
        anyhow!(report_reqwest_error(
            "The transcription server sent an unreadable answer",
            &e
        ))
    })?;
    Ok(parsed.text.trim().to_string())
}

fn truncate(text: &str, limit: usize) -> &str {
    match text.char_indices().nth(limit) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_appends_the_path() {
        assert_eq!(
            endpoint(" http://mac.tail:3773/ ", TRANSCRIBE_PATH).unwrap(),
            "http://mac.tail:3773/api/voice/transcribe"
        );
        assert!(endpoint("mac:3773", TRANSCRIBE_PATH).is_err());
    }
}
