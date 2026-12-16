use crate::{
    Serve,
    server::{Failure, Result},
};
use reqwest::{
    Client, Response,
    multipart::{Form, Part},
};
use serde_json::{Value, json};

pub const VOICES: [&str; 4] = ["af_heart", "bf_emma", "am_puck", "bm_fable"];

pub struct Providers {
    pub config: Serve,
    pub client: Client,
}

async fn bounded(response: reqwest::Result<Response>, limit: usize) -> Result<Vec<u8>> {
    let mut r = response?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        if chunk.len() > limit - bytes.len() {
            return Err(Failure::Upstream);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub fn wav(bytes: &[u8]) -> bool {
    bytes.len() > 44 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE"
}

impl Providers {
    pub async fn chat(&self, history: Vec<Value>, text: &str) -> Result<String> {
        let mut messages = vec![
            json!({"role":"system","content":"You are Familiar, a personal assistant. Be clear, accurate, and concise. You have no tools or live device access."}),
        ];
        for row in history {
            messages.push(json!({"role":"user","content":row["user"]}));
            messages.push(json!({"role":"assistant","content":row["assistant"]}));
        }
        messages.push(json!({"role":"user","content":text}));
        let body = json!({"model":self.config.model,"messages":messages,"stream":false,
            "max_tokens":768,"chat_template_kwargs":{"enable_thinking":false}});
        let response = self
            .client
            .post(format!(
                "{}/chat/completions",
                self.config.llm.trim_end_matches('/')
            ))
            .json(&body)
            .send()
            .await;
        let value: Value = serde_json::from_slice(&bounded(response, 1024 * 1024).await?)
            .map_err(|_| Failure::Upstream)?;
        let reply = &value["choices"][0]["message"]["content"];
        let text = reply.as_str().unwrap_or("").trim();
        if text.is_empty() || text.contains("<think>") || text.len() > 32768 {
            return Err(Failure::Upstream);
        }
        Ok(text.to_owned())
    }

    pub async fn transcribe(&self, bytes: Vec<u8>) -> Result<Value> {
        let base = self.config.stt.as_deref().ok_or(Failure::Unavailable)?;
        if !wav(&bytes) {
            return Err(Failure::BadInput);
        }
        let file = Part::bytes(bytes)
            .file_name("input.wav")
            .mime_str("audio/wav")?;
        let body = Form::new().text("model", "whisper-1").part("file", file);
        let response = self
            .client
            .post(format!(
                "{}/audio/transcriptions",
                base.trim_end_matches('/')
            ))
            .multipart(body)
            .send()
            .await;
        let value: Value = serde_json::from_slice(&bounded(response, 128 * 1024).await?)
            .map_err(|_| Failure::Upstream)?;
        let text = value["text"].as_str().ok_or(Failure::Upstream)?;
        Ok(json!({"text":text}))
    }

    pub async fn synthesize(&self, text: &str, voice: Option<&str>) -> Result<Vec<u8>> {
        let base = self.config.tts.as_deref().ok_or(Failure::Unavailable)?;
        if text.trim().is_empty() || text.len() > 2048 {
            return Err(Failure::BadInput);
        }
        if voice.is_some_and(|v| !VOICES.contains(&v)) {
            return Err(Failure::BadInput);
        }
        let request = json!({"model":"kokoro","voice":voice.unwrap_or(&self.config.voice),
            "input":text,"response_format":"wav"});
        let response = self
            .client
            .post(format!("{}/audio/speech", base.trim_end_matches('/')))
            .json(&request)
            .send()
            .await;
        let bytes = bounded(response, 12 * 1024 * 1024).await?;
        if !wav(&bytes) {
            return Err(Failure::Upstream);
        }
        Ok(bytes)
    }
}
