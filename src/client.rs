use crate::{AUDIO_LIMIT, Ask, Turn, http};
use anyhow::{Result, ensure};
use reqwest::{RequestBuilder, Response};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}
impl Client {
    pub fn new(base: &str, token: String, ca_cert: Option<&Path>) -> Result<Self> {
        ensure!(
            ca_cert.is_none() || reqwest::Url::parse(base)?.scheme() == "https",
            "--ca-cert requires an HTTPS URL"
        );
        Ok(Self {
            http: http(310, ca_cert)?,
            base: base.trim_end_matches('/').to_owned(),
            token,
        })
    }
    async fn send(&self, request: RequestBuilder) -> Result<Response> {
        let response = request.bearer_auth(&self.token).send().await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.json::<Value>().await.unwrap_or_default();
            let msg = body["error"].as_str().unwrap_or("request rejected");
            anyhow::bail!("Familiar returned {status} ({msg})");
        }
        Ok(response)
    }
    pub async fn get(&self, path: &str) -> Result<Value> {
        Ok(self
            .send(self.http.get(format!("{}{path}", self.base)))
            .await?
            .json()
            .await?)
    }
    pub async fn history(&self, id: &str) -> Result<Value> {
        let id = uuid::Uuid::parse_str(id)?;
        self.get(&format!("/v1/conversations/{id}")).await
    }
    pub async fn ask(&self, request: &Ask) -> Result<Turn> {
        Ok(self
            .send(
                self.http
                    .post(format!("{}/v1/turns", self.base))
                    .json(request),
            )
            .await?
            .json()
            .await?)
    }
    pub async fn transcribe(&self, wav: PathBuf) -> Result<Value> {
        let mut audio = Vec::new();
        std::fs::File::open(wav)?
            .take((AUDIO_LIMIT + 1) as u64)
            .read_to_end(&mut audio)?;
        ensure!(audio.len() <= AUDIO_LIMIT, "WAV exceeds 4 MiB");
        Ok(self
            .send(
                self.http
                    .post(format!("{}/v1/audio/transcriptions", self.base))
                    .header("Content-Type", "audio/wav")
                    .body(audio),
            )
            .await?
            .json()
            .await?)
    }
    pub async fn speak(&self, text: &str, path: PathBuf, voice: Option<&str>) -> Result<()> {
        let mut input = json!({"text":text});
        if let Some(voice) = voice {
            input["voice"] = json!(voice);
        }
        let bytes = self
            .send(
                self.http
                    .post(format!("{}/v1/audio/speech", self.base))
                    .json(&input),
            )
            .await?
            .bytes()
            .await?;
        std::fs::File::create_new(path)?.write_all(&bytes)?;
        Ok(())
    }
}
