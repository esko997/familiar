//! The shell is public and immutable. Every live value requires a dedicated
//! dashboard credential. Only explicit grants can cross a history boundary.
use super::{Identity, Result, Shared, store};
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub(super) fn assets() -> Router<Shared> {
    Router::new()
        .route(
            "/sky.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("web/sky.svg"),
                )
            }),
        )
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("web/index.html")) }),
        )
        .route(
            "/dashboard.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("web/dashboard.css"),
                )
            }),
        )
        .route(
            "/dashboard.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("web/dashboard.js"),
                )
            }),
        )
        .route(
            "/orbit.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("web/orbit.svg"),
                )
            }),
        )
        .layer(middleware::from_fn(headers))
}

async fn headers(req: axum::extract::Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    ));
    res
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

const LIMIT: usize = 100;
type Log = Arc<Mutex<VecDeque<Value>>>;
pub(super) struct Activity {
    started: Instant,
    log: Log,
    seen: Mutex<BTreeMap<String, u64>>,
}

impl Activity {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            log: Log::default(),
            seen: Mutex::default(),
        }
    }
    // Fixed categories only. Never include raw paths, request bodies, agent
    // names, upstream errors, headers, transcripts or conversation IDs.
    pub fn request(&self, client: &Identity, path: &str) -> Option<Event> {
        if client.can(crate::access::Scope::Chat) {
            self.seen.lock().unwrap().insert(client.id.clone(), now());
        }
        let kind = match path {
            "/v1/turns" => "chat",
            "/v1/turns/spoken" => "spoken",
            "/v1/audio/transcriptions" => "transcribe",
            "/v1/audio/speech" => "speak",
            // A successful HTTP upgrade says nothing about the voice turn.
            _ => return None,
        };
        Some(self.start(client, kind))
    }
    pub fn start(&self, client: &Identity, kind: &'static str) -> Event {
        Event {
            log: self.log.clone(),
            started: Instant::now(),
            client: client.id.clone(),
            kind,
            outcome: "cancelled",
            voice: None,
            transcription_ms: None,
            synthesis_ms: None,
            first_audio_ms: None,
            ack_ms: None,
            answer_audio_ms: None,
            http_status: None,
            degraded: false,
        }
    }
}

#[derive(Serialize)]
pub(super) struct Event {
    #[serde(skip)]
    log: Log,
    #[serde(skip)]
    started: Instant,
    client: String,
    kind: &'static str,
    pub outcome: &'static str,
    pub http_status: Option<u16>,
    pub voice: Option<String>,
    pub transcription_ms: Option<u64>,
    pub synthesis_ms: Option<u64>,
    pub first_audio_ms: Option<u64>,
    pub ack_ms: Option<u64>,
    pub answer_audio_ms: Option<u64>,
    #[serde(skip)]
    pub degraded: bool,
}
impl Event {
    pub fn elapsed(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        let mut item = json!(self);
        item["duration_ms"] = json!(self.elapsed());
        item["at"] = json!(now());
        let mut log = self.log.lock().unwrap();
        log.push_front(item);
        log.truncate(LIMIT);
    }
}

pub(super) async fn overview(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    let db_ready = sqlx::query("SELECT seq FROM turns LIMIT 1")
        .fetch_optional(&app.db)
        .await
        .is_ok();
    let config = &app.upstream.config;
    let activity = &app.activity;
    let events = activity.log.lock().unwrap().clone();
    let clients = activity.seen.lock().unwrap().clone();
    let quick = app.upstream.quick.as_ref().map(|p| &p.voices);
    Ok(Json(json!({
        "version":env!("CARGO_PKG_VERSION"), "now":now(), "uptime":activity.started.elapsed().as_secs(),
        "conversational":config.conversational, "database_ready":db_ready, "model": config.model, "search":app.upstream.search_url.is_some(),
        "transcription":config.stt.is_some(), "local_decoder":app.upstream.decoder.is_some(),
        "speech":config.tts.is_some(), "fast_voices":quick, "captions":app.captions.is_some(),
        "clients":clients, "events":events, "agents":app.agents.view(),
        "image_generation":app.renderer.is_some(),"images_for":client.images_for,"history_for":client.history_for
    })))
}

pub(super) async fn threads(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    if client.history_for.is_empty() {
        return Err(super::Failure::Forbidden);
    }
    // Apply the allowlist before grouping or limiting. Results cannot reveal
    // whether an ungranted identity even has conversations.
    let rows: Vec<(String, String, i64, i64, String)> = sqlx::query_as(
        "WITH latest AS (
           SELECT owner, thread, count(*) AS n, max(seq) AS last
           FROM turns WHERE owner IN (SELECT value FROM json_each(?))
           GROUP BY owner, thread ORDER BY last DESC LIMIT 50
         )
         SELECT latest.owner,latest.thread,n,created,substr(prompt,1,160)
         FROM latest JOIN turns ON turns.seq=latest.last ORDER BY last DESC",
    )
    .bind(json!(client.history_for).to_string())
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        json!({"conversations":rows.into_iter().map(|(owner,id,count,updated,preview)|json!({
        "owner":owner,"conversation_id":id,"turns":count,"updated_at":updated,"preview":preview
    })).collect::<Vec<_>>()}),
    ))
}

pub(super) async fn history(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path((owner, id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    if !client.history_for.contains(&owner) {
        return Err(super::Failure::Forbidden);
    }
    let turns = store::history(&app.db, &owner, true, &id, 50).await?;
    Ok(Json(
        json!({"owner":owner,"conversation_id":id,"turns":turns}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_content_free() {
        let activity = Activity::new();
        let owner = crate::access::Access::load("test".into(), None)
            .unwrap()
            .identify("test")
            .unwrap();
        for i in 0..110 {
            let mut e = activity.request(&owner, "/v1/turns").unwrap();
            e.transcription_ms = Some(i);
        }
        assert!(activity.request(&owner, "/v1/dashboard").is_none());
        let log = activity.log.lock().unwrap();
        assert_eq!(log.len(), LIMIT);
        assert_eq!(log[0]["transcription_ms"], 109);
        assert_eq!(log[99]["transcription_ms"], 10);
        assert_eq!(log[0]["outcome"], "cancelled");
        assert!(!log[0].to_string().contains("test"));
    }
}
