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
    pub async fn awareness(&self, operation: Option<crate::AwarenessCommand>) -> Result<Value> {
        use crate::AwarenessCommand::*;
        let root = format!("{}/v1/awareness", self.base);
        let request = match operation {
            None => self.http.get(root),
            Some(Traces) => self.http.get(format!("{root}/traces")),
            Some(Page { before }) => self.http.get(root).query(&[("before", before)]),
            Some(Mode { thread, mode }) => {
                ensure!(
                    thread.len() == 64 && thread.bytes().all(|b| b.is_ascii_hexdigit()),
                    "expected the thread ID from familiar awareness"
                );
                self.http
                    .put(format!("{root}/threads/{thread}"))
                    .json(&json!({"mode":mode}))
            }
            Some(Forget { id }) => self.http.delete(format!("{root}/updates/{id}")),
            Some(Dismiss { id }) => self.http.post(format!("{root}/inbox/{id}/ack")),
        };
        Ok(self.send(request).await?.json().await?)
    }
    pub async fn watch(&self, target: &str) -> Result<Value> {
        let req = self
            .http
            .post(format!("{}/v1/watches", self.base))
            .json(&json!({"target":target}));
        Ok(self.send(req).await?.json().await?)
    }
    pub async fn remove_watch(&self, id: &str, ack: bool) -> Result<Value> {
        let id = uuid::Uuid::parse_str(id)?;
        let op = if ack { "ack" } else { "cancel" };
        let req = self
            .http
            .post(format!("{}/v1/watches/{id}/{op}", self.base))
            .json(&json!({}));
        Ok(self.send(req).await?.json().await?)
    }
    pub async fn receipt(&self, id: &str) -> Result<Value> {
        let id = uuid::Uuid::parse_str(id)?;
        self.get(&format!("/v1/actions/{id}/receipt")).await
    }
    pub async fn decide(&self, id: &str, confirm: bool) -> Result<Value> {
        let id = uuid::Uuid::parse_str(id)?;
        let op = if confirm { "confirm" } else { "cancel" };
        let req = self
            .http
            .post(format!("{}/v1/actions/{id}/{op}", self.base))
            .json(&json!({}));
        Ok(self.send(req).await?.json().await?)
    }
    pub async fn draw(&self, prompt: &str, request_id: Option<String>) -> Result<Value> {
        let req = self
            .http
            .post(format!("{}/v1/images", self.base))
            .json(&json!({"prompt":prompt,"request_id":request_id}));
        Ok(self.send(req).await?.json().await?)
    }
    pub async fn png(&self, id: uuid::Uuid) -> Result<Vec<u8>> {
        let response = self
            .send(self.http.get(format!("{}/v1/images/{id}/png", self.base)))
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "image is not ready"
        );
        let bytes = crate::upstream::bounded(Ok(response), 2 * 1024 * 1024)
            .await
            .map_err(|_| anyhow::anyhow!("cannot read image"))?;
        ensure!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "invalid image");
        Ok(bytes)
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
