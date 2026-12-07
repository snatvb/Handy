//! The speech protocol of a T3 Code server, which Handy both calls and serves
//! so either can stand behind the same address. T3 defines it, unversioned:
//! `packages/shared/src/speech.ts` (`encodeSpeechPcmRequest`) in t3code.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

pub const TRANSCRIBE_PATH: &str = "/api/voice/transcribe";
pub const STATUS_PATH: &str = "/api/voice/status";
pub const SAMPLE_RATE: usize = 16_000;
/// T3's `SpeechService` rejects recordings longer than five minutes.
pub const MAX_SAMPLES: usize = SAMPLE_RATE * 60 * 5;
/// T3's `SPEECH_MAX_OPTIONS_BYTES`.
const MAX_OPTIONS_BYTES: usize = 300_000;
pub const MAX_BODY_BYTES: usize = 4 + MAX_OPTIONS_BYTES + MAX_SAMPLES * 4;
pub const HANDY_SERVER: &str = "handy";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechOptions {
    pub speech_language: String,
    pub speech_translate_to_english: bool,
    #[serde(default)]
    pub speech_custom_words: Vec<serde_json::Value>,
    pub speech_remove_filler_words: bool,
    #[serde(default = "default_silence_filtering")]
    pub speech_silence_filtering: bool,
}

fn default_silence_filtering() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
pub struct TranscribeResponse {
    pub text: String,
}

/// A Handy server's answer on [`STATUS_PATH`]. T3 answers there too, in its
/// own shape, without `server`.
#[derive(Serialize, Deserialize)]
pub struct HandyStatus {
    pub server: String,
    pub model: Option<String>,
}

pub fn encode(options: &SpeechOptions, audio: &[f32]) -> Result<Vec<u8>> {
    let options = serde_json::to_vec(options)?;
    let options_len = u32::try_from(options.len())?;
    let mut body = Vec::with_capacity(4 + options.len() + audio.len() * 4);
    body.extend_from_slice(&options_len.to_le_bytes());
    body.extend_from_slice(&options);
    for sample in audio {
        body.extend_from_slice(&sample.clamp(-1.0, 1.0).to_le_bytes());
    }
    Ok(body)
}

pub fn decode(body: &[u8]) -> Result<(SpeechOptions, Vec<f32>)> {
    let length_bytes: [u8; 4] = body
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| anyhow!("Missing speech options"))?;
    let options_len = u32::from_le_bytes(length_bytes) as usize;
    if options_len > MAX_OPTIONS_BYTES || 4 + options_len >= body.len() {
        return Err(anyhow!("Invalid speech options length"));
    }
    let options = serde_json::from_slice(&body[4..4 + options_len])?;
    let pcm = &body[4 + options_len..];
    if !pcm.len().is_multiple_of(4) {
        return Err(anyhow!("PCM is not whole 32-bit samples"));
    }
    let samples: Vec<f32> = pcm
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect();
    if samples.len() > MAX_SAMPLES {
        return Err(anyhow!("Recording is longer than five minutes"));
    }
    if samples
        .iter()
        .any(|sample| !sample.is_finite() || sample.abs() > 1.0)
    {
        return Err(anyhow!("PCM samples must be finite and within [-1, 1]"));
    }
    Ok((options, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(language: &str) -> SpeechOptions {
        SpeechOptions {
            speech_language: language.to_string(),
            speech_translate_to_english: false,
            speech_custom_words: Vec::new(),
            speech_remove_filler_words: false,
            speech_silence_filtering: true,
        }
    }

    #[test]
    fn request_is_length_prefixed_options_then_f32_pcm() {
        let body = encode(&options("ru"), &[0.5, -2.0]).unwrap();
        let options_len = u32::from_le_bytes(body[..4].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&body[4..4 + options_len]).unwrap();
        assert_eq!(json["speechLanguage"], "ru");
        assert_eq!(json["speechCustomWords"], serde_json::json!([]));
        let pcm = &body[4 + options_len..];
        assert_eq!(f32::from_le_bytes(pcm[..4].try_into().unwrap()), 0.5);
        assert_eq!(f32::from_le_bytes(pcm[4..].try_into().unwrap()), -1.0);
    }

    #[test]
    fn decode_reads_back_what_encode_wrote() {
        let body = encode(&options("en"), &[0.25, -0.75]).unwrap();
        let (decoded, samples) = decode(&body).unwrap();
        assert_eq!(decoded.speech_language, "en");
        assert_eq!(samples, vec![0.25, -0.75]);
    }

    #[test]
    fn decode_rejects_bodies_without_audio_or_with_partial_samples() {
        let empty = encode(&options("en"), &[]).unwrap();
        assert!(decode(&empty).is_err());
        let mut partial = encode(&options("en"), &[0.1]).unwrap();
        partial.pop();
        assert!(decode(&partial).is_err());
    }
}
