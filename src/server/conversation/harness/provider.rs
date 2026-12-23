//! All model requests in an inquiry go through this one transport.
//! Supports live SSE sentence streaming into TTS as well as standard JSON responses.
use super::{App, Identity, Stop};
use crate::spoken::{self, Opening};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_CONTEXT: usize = 160 * 1024;
const MAX_REPLY: usize = 128 * 1024;

pub(super) struct Provider<'a> {
    app: &'a App,
    client: &'a Identity,
    http: reqwest::Client,
}

impl<'a> Provider<'a> {
    pub(super) fn new(app: &'a App, client: &'a Identity) -> Result<Self, Stop> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .build()
            .map_err(|_| Stop::Provider)?;

        Ok(Self { app, client, http })
    }

    pub(super) async fn complete(
        &self,
        messages: &[Value],
        offered: &[Value],
        single_call: bool,
        focused: bool,
        stream_tx: Option<&Opening>,
    ) -> Result<Value, Stop> {
        let provider = &self.app.upstream.config;
        let model = self
            .app
            .workspace(self.client)
            .and_then(|cfg| cfg.harness.as_ref())
            .ok_or(Stop::Expired)?;
        let mut body = json!({
            "model": provider.model,
            "messages": messages,
            "temperature": 0.2,
            "stream": stream_tx.is_some()
        });
        if !offered.is_empty() {
            body["tools"] = json!(offered);
            body["tool_choice"] = json!("auto");
            body["parallel_tool_calls"] = json!(!single_call);
        }
        if focused {
            crate::upstream::configure_focused_generation(&mut body, model.reasoning_budget_tokens);
        } else {
            crate::upstream::configure_generation(&mut body);
        }
        let payload = serde_json::to_vec(&body).map_err(|_| Stop::Protocol)?;
        if payload.len() > MAX_CONTEXT {
            return Err(Stop::ContextLimit);
        }
        // Bind every request to the explicitly trusted endpoint, even when
        // a shared provider silently accepts stale aliases after a switch.
        model
            .advertised(&self.http)
            .await
            .ok_or(Stop::ModelMismatch)?;
        if !self.app.tool_harness(self.client) {
            return Err(Stop::Expired);
        }
        let response = self
            .http
            .post(format!(
                "{}/chat/completions",
                provider.llm.trim_end_matches('/')
            ))
            .header("content-type", "application/json")
            .body(payload)
            .send()
            .await
            .map_err(|_| Stop::Provider)?
            .error_for_status()
            .map_err(|_| Stop::Provider)?;
        let streamed = spoken::read_completion(response, MAX_REPLY, stream_tx)
            .await
            .map_err(|_| Stop::Provider)?;
        let result = streamed.value;
        if result.get("error").is_some() {
            return Err(Stop::Provider);
        }
        if result.get("model").is_some_and(|id| id != &provider.model) {
            return Err(Stop::ModelMismatch);
        }
        if !self.app.tool_harness(self.client) {
            return Err(Stop::Expired);
        }
        Ok(result)
    }
}
