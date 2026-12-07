//! Client for the speech endpoint of a T3 Code server, which runs the same
//! transcribe.cpp engine. The request format is T3's own and unversioned:
//! `packages/shared/src/speech.ts` (`encodeSpeechPcmRequest`) in t3code.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

use crate::llm_client::{report_reqwest_error, shared_client};
use crate::settings::RemoteTranscription;

const TRANSCRIBE_PATH: &str = "/api/voice/transcribe";
const SAMPLE_RATE: usize = 16_000;
/// T3's `SpeechService` rejects recordings longer than five minutes.
const MAX_SAMPLES: usize = SAMPLE_RATE * 60 * 5;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const ERROR_BODY_LIMIT: usize = 300;

/// Handy applies its own dictionary and filler-word removal afterwards, so
/// the server only recognises.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpeechOptions<'a> {
    speech_language: &'a str,
    speech_translate_to_english: bool,
    speech_custom_words: [(); 0],
    speech_remove_filler_words: bool,
    speech_silence_filtering: bool,
}

#[derive(Deserialize)]
struct TranscribeResponse {
    text: String,
}

/// What a remote run is asked to do, read from Handy's settings.
pub struct RemoteRequest<'a> {
    pub language: &'a str,
    pub translate_to_english: bool,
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
            "The recording is {:.0}s long; the T3 Code server accepts at most {}s",
            audio.len() as f64 / SAMPLE_RATE as f64,
            MAX_SAMPLES / SAMPLE_RATE
        ));
    }
    let url = endpoint(&remote.url)?;
    let body = encode_request(&request, audio)?;
    let token = remote.token.trim().to_string();
    std::thread::scope(|scope| {
        scope
            .spawn(|| tauri::async_runtime::block_on(post(&url, &token, body)))
            .join()
            .map_err(|_| anyhow!("The T3 Code request thread panicked"))?
    })
}

fn endpoint(base: &str) -> Result<String> {
    let base = base.trim().trim_end_matches('/');
    let parsed = reqwest::Url::parse(base).context("The T3 Code server address is not a URL")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(anyhow!(
            "The T3 Code server address must start with http:// or https://"
        ));
    }
    Ok(format!("{base}{TRANSCRIBE_PATH}"))
}

fn encode_request(request: &RemoteRequest<'_>, audio: &[f32]) -> Result<Vec<u8>> {
    let options = serde_json::to_vec(&SpeechOptions {
        speech_language: request.language,
        speech_translate_to_english: request.translate_to_english,
        speech_custom_words: [],
        speech_remove_filler_words: false,
        speech_silence_filtering: true,
    })?;
    let options_len = u32::try_from(options.len())?;
    let mut body = Vec::with_capacity(4 + options.len() + audio.len() * 4);
    body.extend_from_slice(&options_len.to_le_bytes());
    body.extend_from_slice(&options);
    for sample in audio {
        body.extend_from_slice(&sample.clamp(-1.0, 1.0).to_le_bytes());
    }
    Ok(body)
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
        .map_err(|e| anyhow!(report_reqwest_error("T3 Code transcription failed", &e)))?;
    let status = response.status();
    if !status.is_success() {
        let detail = response.text().await.unwrap_or_default();
        return Err(anyhow!(
            "T3 Code server answered {status}: {}",
            truncate(&detail, ERROR_BODY_LIMIT)
        ));
    }
    let parsed: TranscribeResponse = response.json().await.map_err(|e| {
        anyhow!(report_reqwest_error(
            "T3 Code sent an unreadable answer",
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
    fn request_is_length_prefixed_options_then_f32_pcm() {
        let request = RemoteRequest {
            language: "ru",
            translate_to_english: false,
        };
        let body = encode_request(&request, &[0.5, -2.0]).unwrap();
        let options_len = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
        let options: serde_json::Value = serde_json::from_slice(&body[4..4 + options_len]).unwrap();
        assert_eq!(options["speechLanguage"], "ru");
        assert_eq!(options["speechCustomWords"], serde_json::json!([]));
        let pcm = &body[4 + options_len..];
        assert_eq!(pcm.len(), 8);
        assert_eq!(f32::from_le_bytes(pcm[..4].try_into().unwrap()), 0.5);
        assert_eq!(f32::from_le_bytes(pcm[4..].try_into().unwrap()), -1.0);
    }

    #[test]
    fn endpoint_appends_the_transcribe_path() {
        assert_eq!(
            endpoint(" http://mac.tail:3773/ ").unwrap(),
            "http://mac.tail:3773/api/voice/transcribe"
        );
        assert!(endpoint("mac:3773").is_err());
    }
}
