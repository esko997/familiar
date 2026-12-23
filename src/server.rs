mod actions;
mod assistants;
mod awareness;
mod briefing;
mod conversation;
mod dashboard;
mod dialog;
mod handbook;
mod images;
mod library;
mod mcp_clients;
mod personal_memory;
mod questions;
mod recent;
mod watch;
use crate::{AUDIO_LIMIT, Ask, Serve, Turn, http, spoken, store, upstream::Providers};
use crate::{
    access::{Access, Identity, Scope},
    agents::{Feed, Snapshot},
};
use axum::{Extension, extract::MatchedPath, http::Method};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use axum_server::tls_rustls::{RustlsConfig, from_tcp_rustls};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use tokio::sync::Semaphore;

#[derive(Debug)]
pub enum Failure {
    BadInput,
    Forbidden,
    NotFound,
    NoFirmware,
    NoImage,
    NoAction,
    NoWatch,
    Conflict,
    Busy,
    Unavailable,
    Database,
    Upstream,
    Timeout,
}
pub type Result<T> = std::result::Result<T, Failure>;

impl From<sqlx::Error> for Failure {
    fn from(_: sqlx::Error) -> Self {
        Self::Database
    }
}
impl From<reqwest::Error> for Failure {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Self::Timeout
        } else {
            Self::Upstream
        }
    }
}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        use Failure::*;
        let (status, message) = match self {
            Forbidden => (StatusCode::FORBIDDEN, "permission denied"),
            BadInput => (StatusCode::BAD_REQUEST, "invalid input"),
            NoFirmware => (StatusCode::NOT_FOUND, "no firmware available"),
            NoWatch => (StatusCode::NOT_FOUND, "Watch unavailable"),
            NoAction => (StatusCode::NOT_FOUND, "Action unavailable or expired"),
            NoImage => (StatusCode::NOT_FOUND, "image not found"),
            NotFound => (StatusCode::NOT_FOUND, "conversation not found"),
            Conflict => (
                StatusCode::CONFLICT,
                "request_id reused with different input",
            ),
            Busy => (StatusCode::TOO_MANY_REQUESTS, "busy, retry later"),
            Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "provider not configured"),
            Database => (StatusCode::SERVICE_UNAVAILABLE, "storage error"),
            Upstream => (StatusCode::BAD_GATEWAY, "provider failed"),
            Timeout => (StatusCode::GATEWAY_TIMEOUT, "provider timed out"),
        };
        (status, Json(json!({"error":message}))).into_response()
    }
}

struct App {
    awareness: Option<awareness::Workspace>,
    working_memory: awareness::WorkingMemory,
    traces: conversation::Traces,
    handbook: Option<handbook::Handbook>,
    library: Option<Arc<library::Library>>,
    mcp_clients: Option<Arc<mcp_clients::McpClients>>,
    access: Access,
    actions: actions::Actions,
    activity: dashboard::Activity,
    acks: dialog::Acknowledgements,
    renderer: Option<images::Renderer>,
    agents: Feed,
    observer: Option<crate::observer::Observer>,
    watches: Option<crate::watches::Watches>,
    db: sqlx::SqlitePool,
    upstream: Providers,
    turns: Semaphore,
    speech: Semaphore,
    firmware: Semaphore,
    captions: Option<crate::live::Worker>,
    capture: Semaphore,
}
type Shared = Arc<App>;

async fn auth(
    State(app): State<Shared>,
    path: MatchedPath,
    mut request: Request,
    next: Next,
) -> Response {
    let supplied = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("");
    let Some(client) = app.access.identify(supplied) else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(json!({"error":"unauthorized"})),
        )
            .into_response();
    };
    use Scope::*;
    let allowed = match path.as_str() {
        "/v1/actions/{id}/confirm" | "/v1/actions/{id}/cancel" => {
            client.can(Notes) || client.can(Dispatch) || client.can(Memory)
        }
        "/v1/actions/{id}/receipt" => client.can(Dispatch),
        "/v1/images" if request.method() == Method::POST => client.can(Images),
        "/v1/images" => {
            (client.can(Images) && client.can(History)) || !client.images_for.is_empty()
        }
        "/v1/images/{id}" | "/v1/images/{id}/png" | "/v1/images/{id}/preview" => {
            client.can(Images) || !client.images_for.is_empty()
        }
        "/v1/dashboard"
        | "/v1/dashboard/conversations"
        | "/v1/dashboard/conversations/{owner}/{id}" => client.can(Dashboard),
        "/v1/watches" | "/v1/watches/next" | "/v1/watches/{id}/ack" | "/v1/watches/{id}/cancel" => {
            client.can(Agents)
        }
        "/v1/agents" if request.method() == Method::PUT => client.can(Publish),
        "/v1/agents" | "/v1/agents/sessions" | "/v1/agents/attention" | "/v1/agents/briefing" => {
            client.can(Agents)
        }
        "/v1/awareness/traces" => client.id == "owner" && app.tool_harness(&client),
        "/v1/awareness"
        | "/v1/awareness/threads/{id}"
        | "/v1/awareness/updates/{id}"
        | "/v1/awareness/inbox/{id}/ack" => app.workspace(&client).is_some(),
        "/v1/recent" => client.can(Memory) && app.access.partner(&client).is_some(),
        "/v1/status" => !client.can(Publish) && !client.can(Dashboard),
        "/v1/conversations" | "/v1/conversations/{id}" => client.can(History),
        "/v1/turns"
        | "/v1/turns/spoken"
        | "/v1/audio/listen"
        | "/v1/audio/dialog"
        | "/v1/audio/speech"
        | "/v1/audio/transcriptions"
        | "/v1/firmware/cores3"
        | "/v1/firmware/cores3/image" => client.can(Chat),
        _ => false,
    };
    if !allowed {
        return Failure::Forbidden.into_response();
    }
    let event = app.activity.request(&client, path.as_str());
    request.extensions_mut().insert(client);
    let mut r = next.run(request).await;
    if let Some(mut event) = event {
        event.outcome = if r.status().is_success() {
            "ok"
        } else {
            "failed"
        };
        event.http_status = Some(r.status().as_u16());
    }
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    r
}

async fn publish(State(app): State<Shared>, Json(snapshot): Json<Snapshot>) -> Result<StatusCode> {
    app.agents.publish(snapshot)?;
    Ok(StatusCode::NO_CONTENT)
}
impl App {
    fn sessions(&self) -> Option<crate::observer::Snapshot> {
        self.observer.as_ref()?.snapshot()
    }
}
async fn sessions(State(app): State<Shared>) -> Json<Value> {
    let Some(s) = app.sessions() else {
        return Json(json!({"fresh":false,"hosts":[],"sessions":[]}));
    };
    let rows:Vec<_>=s.agents.iter().map(|a|json!({"host":a.host,"project":a.project,"tab":a.tab,"task":a.task,"harness":a.harness,"state":a.state,"round_end":a.round_end})).collect();
    Json(json!({"fresh":true,"hosts":s.hosts,"sessions":rows}))
}
async fn agents(State(app): State<Shared>) -> Json<Value> {
    Json(app.agents.view())
}
async fn attention(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> &'static str {
    if let Some(w) = &app.watches
        && (w.pending(client.group()).await.unwrap_or(false)
            || !awareness::notices(&app, &client, "notify")
                .await
                .unwrap_or_default()
                .is_empty())
    {
        return if app.agents.attention().is_some_and(|n| n > 0) {
            "watch+pending"
        } else {
            "watch"
        };
    }
    match app.agents.attention() {
        Some(0) => "clear",
        Some(_) => "pending",
        None => "unavailable",
    }
}
async fn briefing(State(app): State<Shared>) -> Json<Value> {
    Json(json!({"briefing":app.agents.view()["briefing"]}))
}
async fn status(State(app): State<Shared>, Extension(client): Extension<Identity>) -> Json<Value> {
    let c = &app.upstream.config;
    let mut voices = crate::upstream::VOICES.to_vec();
    if let Some(piper) = &app.upstream.quick {
        voices.extend_from_slice(&piper.voices);
    }
    Json(
        json!({"name":"Familiar","tool_harness":app.tool_harness(&client),"awareness":app.workspace(&client).is_some(),"awareness_pilot_until":app.workspace(&client).and_then(|a| a.pilot_until),"handbook":app.handbook.is_some() && client.can(Scope::Search),"library":library::allowed(&app, &client),"personal_memory":client.can(Scope::Memory),"mcp_servers":app.mcp_clients.as_ref().map(|m| m.server_ids(&client)).unwrap_or_default(),"questions":app.actions.questions.enabled() && client.can(Scope::Questions),"assistants":app.actions.assistants.as_ref().filter(|_|client.can(Scope::Assistants)).map(|api|api.names()).unwrap_or_default(),"conversational":c.conversational,"project_memory":client.can(Scope::Memory),"linked":app.access.partner(&client).is_some(),"shared_recent":app.access.companion(&client).is_some(),"existing_agents":app.actions.existing.is_some() && client.can(Scope::Dispatch),"workspace":app.actions.workspace.is_some() && client.can(Scope::Workspace),"dispatch":app.actions.dispatch.is_some() && client.can(Scope::Dispatch),"notes":app.actions.notes.is_some() && client.can(Scope::Notes),"image_generation":app.renderer.is_some() && client.can(Scope::Images),"voice_choices":voices,"live_captions":app.captions.is_some(),"voice_dialog":app.captions.is_some() && c.stt.is_some() && c.tts.is_some(),"quick_voice":app.upstream.quick.is_some(),"version":env!("CARGO_PKG_VERSION"),"model":c.model,
        "device":client.id!="owner","agents_read":client.can(Scope::Agents),"watches":client.can(Scope::Agents)&&app.watches.is_some(),"agent_sessions":client.can(Scope::Agents) && app.sessions().is_some(),
        "search_configured":client.can(Scope::Search) && app.upstream.search_url.is_some(),"timezone":c.timezone,
        "spoken_turns":c.tts.is_some(), "transcription_configured":c.stt.is_some(),"speech_configured":c.tts.is_some()}),
    )
}
// Both endpoints read from one atomically replaced, fixed file. The board
// authenticates the header and checks the signed hash before touching flash.
async fn firmware_header(State(app): State<Shared>) -> Result<Response> {
    firmware(&app, false).await
}
async fn firmware_image(State(app): State<Shared>) -> Result<Response> {
    firmware(&app, true).await
}
async fn firmware(app: &App, image: bool) -> Result<Response> {
    use tokio::io::AsyncReadExt;
    const HEADER: usize = 128;
    const LIMIT: usize = 2 * 1024 * 1024;
    let _permit = app.firmware.try_acquire().map_err(|_| Failure::Busy)?;
    let path = app
        .upstream
        .config
        .cores3_ota
        .as_ref()
        .ok_or(Failure::NoFirmware)?;
    let mut file = tokio::fs::File::open(path).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Failure::NoFirmware
        } else {
            Failure::Upstream
        }
    })?;
    let mut header = [0; HEADER];
    file.read_exact(&mut header)
        .await
        .map_err(|_| Failure::Upstream)?;
    let size = u32::from_be_bytes(header[12..16].try_into().unwrap()) as usize;
    let meta = file.metadata().await.map_err(|_| Failure::Upstream)?;
    if !meta.is_file()
        || &header[..8] != b"FAM3OTA1"
        || !(1..=LIMIT).contains(&size)
        || meta.len() != (HEADER + size) as u64
    {
        return Err(Failure::Upstream);
    }
    let bytes = if image {
        let mut data = vec![0; size];
        file.read_exact(&mut data)
            .await
            .map_err(|_| Failure::Upstream)?;
        data
    } else {
        header.to_vec()
    };
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

async fn ready(State(app): State<Shared>) -> Result<StatusCode> {
    sqlx::query("SELECT seq FROM turns LIMIT 1")
        .fetch_optional(&app.db)
        .await?;
    Ok(StatusCode::OK)
}
async fn list(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    Ok(Json(
        store::conversations(&app.db, &client.id, client.can(Scope::Agents)).await?,
    ))
}
async fn history(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let turns = store::history(&app.db, &client.id, client.can(Scope::Agents), &id, 50).await?;
    Ok(Json(json!({"conversation_id":id,"turns":turns})))
}
async fn ask(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Json(input): Json<Ask>,
) -> Result<Json<Turn>> {
    turn(&app, &client, input, None).await.map(Json)
}
async fn turn(
    app: &App,
    client: &Identity,
    input: Ask,
    opening: Option<spoken::Opening>,
) -> Result<Turn> {
    handle_turn(app, client, input, opening, None, false).await
}
async fn turn_with_cues(
    app: &App,
    client: &Identity,
    input: Ask,
    opening: Option<spoken::Opening>,
    cues: Option<dialog::CueSender>,
) -> Result<Turn> {
    handle_turn(app, client, input, opening, cues, false).await
}
async fn handle_turn(
    app: &App,
    client: &Identity,
    input: Ask,
    opening: Option<spoken::Opening>,
    cues: Option<dialog::CueSender>,
    explicit_image: bool,
) -> Result<Turn> {
    if input.text.trim().is_empty()
        || input.text.len() > 8192
        || input
            .request_id
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
        || input
            .conversation_id
            .as_ref()
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_err())
    {
        return Err(Failure::BadInput);
    }
    // One model slot, no unbounded queue or overlapping updates to the same thread.
    let _permit = app.turns.try_acquire().map_err(|_| Failure::Busy)?;
    let agents = client.can(Scope::Agents);
    if let Some(mut cached) = store::replay(&app.db, &client.id, agents, &input).await? {
        app.actions.replay(&client.id, &mut cached);
        return Ok(cached);
    }
    let mut history = match &input.conversation_id {
        Some(id) => store::history(&app.db, &client.id, agents, id, 8).await?,
        None => vec![],
    };
    if input.revise_id.is_some() {
        return conversation::revise(app, client, input).await;
    }
    if !explicit_image
        && let Some(answer) = awareness::resolve(app, client, &input, history.last()).await?
    {
        return awareness::respond(app, client, input, answer).await;
    }
    if !explicit_image && briefing::requested(&input.text) {
        return briefing::speak(app, client, input).await;
    }
    if !explicit_image
        && app.actions.questions.enabled()
        && let Some(intent) = questions::parse(&input.text)
        && (!app.tool_harness(client)
            || matches!(
                intent,
                questions::Intent::Pick(_) | questions::Intent::Read(true)
            ))
    {
        return questions::handle(app, client, input, intent).await;
    }
    if !explicit_image
        && !app.tool_harness(client)
        && let Some(query) = handbook::parse(&input.text)
    {
        return handbook::handle(app, client, input, query).await;
    }
    if !explicit_image
        && app.library.is_some()
        && !app.tool_harness(client)
        && let Some((write, query)) = library::parse(&input.text)
    {
        return library::handle(app, client, input, write, query).await;
    }
    if !explicit_image
        && app.workspace(client).is_some()
        && !app.tool_harness(client)
        && matches!(
            input
                .text
                .trim()
                .trim_end_matches(['.', '!', '?'])
                .to_ascii_lowercase()
                .as_str(),
            "where were we" | "where did we leave off"
        )
        && (app.access.companion(client).is_some() || app.access.partner(client).is_some())
    {
        return recent::reply(app, client, input, false).await;
    }
    if let Some(resume) = recent::command(&input.text) {
        return recent::reply(app, client, input, resume).await;
    }
    if let Some(intent) = crate::memory::parse(&input.text) {
        return actions::memory(app, client, input, intent).await;
    }
    if !explicit_image
        && let Some(api) = &app.actions.assistants
        && let Some(route) = assistants::route(app, client, &input).await?
    {
        return assistants::respond(app, client, api, input, route).await;
    }
    if !explicit_image
        && client.can(Scope::Search)
        && let Some(previous) = history.last()
        && let Some(answer) = crate::search::provenance(&input.text, previous, &app.upstream.zone)
    {
        return store::create(
            &app.db,
            &client.id,
            false,
            input,
            answer,
            vec![],
            store::Kind::Chat,
        )
        .await;
    }
    let conversational = app.upstream.config.conversational;
    if let Some(intent) = crate::notes::parse(&input.text)
        && (!conversational || intent != crate::notes::Intent::Invalid)
    {
        return actions::propose(app, client, input, intent).await;
    }
    if !conversational {
        if let Some(request) = crate::dispatch::workspace::parse(&input.text) {
            return actions::workspace(app, client, input, request).await;
        }
        if let Some(intent) = crate::dispatch::parse(&input.text) {
            return actions::dispatch(app, client, input, intent).await;
        }
    }
    recent::context(app, client, &mut history).await?;
    history.retain(|turn| turn["private"] != true);
    if let Some(prompt) = images::description(&input.text) {
        if !client.can(Scope::Images) {
            return Err(Failure::Forbidden);
        }
        let renderer = app.renderer.as_ref().ok_or(Failure::Unavailable)?;
        images::validate(prompt)?;
        if (conversational || opening.is_some()) && !explicit_image {
            let subject = prompt.to_string();
            return actions::image(app, client, input, subject).await;
        }
        let reply = store::create(
            &app.db,
            &client.id,
            false,
            input,
            "I’ve queued your picture. It should be ready in a little while.".into(),
            vec![],
            store::Kind::Image,
        )
        .await?;
        renderer.wake();
        return Ok(reply);
    }
    history.retain(|t| t.get("image_id").is_none());
    let previous: Vec<_> = history
        .iter()
        .rev()
        .take_while(|t| t["agent_status"] == true)
        .filter_map(|t| t["user"].as_str())
        .collect();
    if let Some(target) = crate::agents::watch_target(&input.text, &previous)
        && (!conversational
            || target.is_empty()
            || app
                .sessions()
                .is_some_and(|s| crate::agents::targets(&s, &target).len() == 1))
    {
        return watch::spoken(app, client, input, &target).await;
    }
    let status = if conversational {
        if agents
            && client.group() == "owner"
            && input.text.to_ascii_lowercase().split_whitespace().any(|s| {
                matches!(
                    s.trim_matches(|c: char| !c.is_alphabetic()),
                    "said"
                        | "say"
                        | "response"
                        | "answer"
                        | "reply"
                        | "verbatim"
                        | "conclude"
                        | "replied"
                        | "returned"
                        | "output"
                )
            })
        {
            return conversation::respond(app, client, input, history, opening, cues).await;
        }
        if crate::search::direct_spoken(&input.text)
            || (client.can(Scope::Search)
                && app.upstream.search_url.is_some()
                && crate::search::briefing(&input.text).is_some())
        {
            None
        } else if agents
            && !app.tool_harness(client)
            && let Some(answer) =
                app.agents
                    .quick_answer(app.sessions().as_ref(), &input.text, &previous)
        {
            Some(answer)
        } else {
            return conversation::respond(app, client, input, history, opening, cues).await;
        }
    } else {
        app.agents
            .local_status(app.sessions().as_ref(), &input.text, &previous, agents)
    };
    if let Some(answer) = status {
        if !agents {
            return Err(Failure::Forbidden);
        }
        return conversation::status_result(app, client, input, answer).await;
    }
    history.retain(|t| t["agent_status"] != true);
    chat(app, client, input, history, opening).await
}

async fn chat(
    app: &App,
    client: &Identity,
    input: Ask,
    history: Vec<Value>,
    opening: Option<spoken::Opening>,
) -> Result<Turn> {
    let agents = client.can(Scope::Agents);
    if awareness::needs_evidence(app, client, &input.text) {
        return store::create(
            &app.db,
            &client.id,
            false,
            input,
            awareness::UNVERIFIED.into(),
            vec![],
            store::Kind::Private,
        )
        .await;
    }
    let private = awareness::private_topic(app, client, &input.text);
    let (answer, sources) = tokio::time::timeout(
        std::time::Duration::from_secs(app.upstream.config.timeout),
        app.upstream.chat(
            history,
            client.can(Scope::Search) && !private,
            agents,
            &awareness::style(app, client).await?,
            &input.text,
            opening,
        ),
    )
    .await
    .map_err(|_| Failure::Timeout)??;
    store::create(
        &app.db,
        &client.id,
        false,
        input,
        answer,
        sources,
        if private {
            store::Kind::Private
        } else {
            store::Kind::Chat
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Voice {
    voice: String,
}

fn check_voice(app: &App, voice: &str) -> Result<()> {
    if !crate::upstream::VOICES.contains(&voice)
        && !app
            .upstream
            .quick
            .as_ref()
            .is_some_and(|piper| piper.voices.contains(&voice))
    {
        return Err(Failure::BadInput);
    }
    if app.upstream.config.tts.is_none() {
        return Err(Failure::Unavailable);
    }
    Ok(())
}

async fn spoken_turn(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Query(v): Query<Voice>,
    Json(input): Json<Ask>,
) -> Result<Response> {
    check_voice(&app, &v.voice)?;
    let _permit = app.speech.try_acquire().map_err(|_| Failure::Busy)?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    // Structured concurrency keeps synthesis tied to this request even
    // when the model fails or a device disconnects. Replays skip the model.
    let early = async {
        let Some(line) = rx.recv().await else {
            return Ok::<_, Failure>(None);
        };
        let wave = app.upstream.synthesize(&line, Some(&v.voice)).await.ok();
        Ok(Some((line, wave)))
    };
    let (answer, preview) = tokio::try_join!(turn(&app, &client, input, Some(tx)), early)?;
    let text = if answer.verbatim && answer.text.len() > 450 {
        "This reply needs the streaming voice connection. Please try again or ask for a summary."
            .into()
    } else if answer.verbatim {
        answer.text.clone()
    } else {
        spoken::passage(&answer.text)
    };
    let cut = spoken::split(&text);
    let wave = match preview {
        Some((line, wave)) if line == text[..cut] => wave,
        _ => app
            .upstream
            .synthesize(&text[..cut], Some(&v.voice))
            .await
            .ok(),
    };
    let wav = wave
        .as_deref()
        .filter(|bytes| bytes.len() <= 2 * 1024 * 1024 - 4096)
        .unwrap_or_default();
    Ok((
        [(header::CONTENT_TYPE, "application/vnd.familiar.spoken")],
        spoken::packet(&answer, &text, cut, wav),
    )
        .into_response())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Speech {
    text: String,
    voice: Option<String>,
}
async fn speak(State(app): State<Shared>, Json(input): Json<Speech>) -> Result<Response> {
    let _permit = app.speech.try_acquire().map_err(|_| Failure::Busy)?;
    let wav = app
        .upstream
        .synthesize(&input.text, input.voice.as_deref())
        .await?;
    Ok(([(header::CONTENT_TYPE, "audio/wav")], wav).into_response())
}
async fn transcribe(State(app): State<Shared>, audio: Bytes) -> Result<Json<Value>> {
    let _permit = app.speech.try_acquire().map_err(|_| Failure::Busy)?;
    Ok(Json(app.upstream.transcribe(audio.to_vec()).await?))
}

async fn listen(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    upgrade: axum::extract::WebSocketUpgrade,
) -> Result<Response> {
    socket_route(app, client, upgrade, false)
}
async fn dialog_turn(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    upgrade: axum::extract::WebSocketUpgrade,
) -> Result<Response> {
    socket_route(app, client, upgrade, true)
}
fn socket_route(
    app: Shared,
    client: Identity,
    upgrade: axum::extract::WebSocketUpgrade,
    interactive: bool,
) -> Result<Response> {
    use axum::extract::ws::Message;
    if app.captions.is_none() || (interactive && app.upstream.config.tts.is_none()) {
        return Err(Failure::Unavailable);
    }
    Ok(upgrade
        .max_frame_size(8192)
        .max_message_size(8192)
        .on_upgrade(move |mut socket| async move {
            let Ok(_capture) = app.capture.try_acquire() else {
                return;
            };
            let Some(worker) = app.captions.as_ref() else {
                return;
            };
            let Ok(Ok(wav)) = tokio::time::timeout(
                crate::live::CAPTURE_TIMEOUT,
                crate::live::capture(&mut socket, worker),
            )
            .await
            else {
                return;
            };
            // Measure from the completed hold. Time spent speaking is excluded.
            let mut event = app
                .activity
                .start(&client, if interactive { "voice" } else { "listen" });
            let Ok(_permit) = app.speech.try_acquire() else {
                event.outcome = "busy";
                return;
            };
            let result = app.upstream.transcribe(wav).await;
            event.transcription_ms = Some(event.elapsed());
            drop(_permit);
            drop(_capture);
            if let Ok(result) = result
                && let Some(text) = result["text"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= crate::live::MAX_TRANSCRIPT)
            {
                if socket
                    .send(Message::Text(format!("F{text}").into()))
                    .await
                    .is_err()
                {
                    return;
                }
                if interactive {
                    dialog::run(socket, &app, client, text.to_owned(), &mut event).await;
                } else {
                    event.outcome = "ok";
                }
            } else {
                event.outcome = "failed";
            }
        }))
}
async fn shutdown() {
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
    tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
}
pub async fn run(config: Serve, secret: String) -> anyhow::Result<()> {
    let access = Access::load(secret, config.devices_file.as_deref())?;
    let tls = match (&config.tls_cert, &config.tls_key) {
        (Some(cert), Some(key)) => Some(RustlsConfig::from_pem_file(cert, key).await?),
        (None, None) => None,
        _ => anyhow::bail!("HTTPS requires both --tls-cert and --tls-key"),
    };
    let search_url = config
        .searxng_url
        .as_deref()
        .map(crate::search::endpoint)
        .transpose()?;
    let zone = jiff::tz::TimeZone::get(&config.timezone)?;
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    let db = store::open(&config.database).await?;
    let client = http(config.timeout, None)?;
    let (captions, quick, decoder) = if let Some(path) = &config.speech_dir {
        let root = path.canonicalize()?;
        anyhow::ensure!(
            root.join("helper").is_file()
                && root.join("listen").is_dir()
                && root.join("piper").is_dir(),
            "Incomplete speech directory"
        );
        let captions = crate::live::Worker::new(&root, "listen");
        let quick = crate::live::Piper::new(&root).await;
        captions.preload().await;
        let decoder = if root.join("gpu/worker").is_file() {
            let decoder = crate::live::Worker::new(&root, "gpu");
            // Compile Vulkan kernels once before the first real hold.
            let _ = decoder.recognize(&[0; 16000]).await;
            Some(decoder)
        } else {
            None
        };
        (Some(captions), Some(quick), decoder)
    } else {
        (None, None, None)
    };
    let renderer = images::Renderer::open(&db, config.image_url.as_deref()).await?;
    crate::memory::migrate(&db).await?;
    crate::dispatch::migrate(&db).await?;
    crate::dispatch::workspace::migrate(&db).await?;
    let observer = crate::observer::Observer::open(config.connectors.as_deref())?;
    let watches = match &observer {
        Some(o) => Some(crate::watches::Watches::open(&db, o).await?),
        None => None,
    };
    let awareness = awareness::Workspace::open(
        config.connectors.as_deref(),
        &db,
        observer.is_some(),
        &config.database,
    )
    .await?;
    if let Some(model) = awareness.as_ref().and_then(|cfg| cfg.harness.as_ref()) {
        anyhow::ensure!(
            model.matches(&config),
            "the tool harness requires the explicitly trusted conversational URL and model"
        );
    }
    let app = Arc::new(App {
        awareness,
        working_memory: awareness::WorkingMemory::default(),
        traces: conversation::Traces::default(),
        renderer,
        handbook: handbook::Handbook::open(config.connectors.as_deref())?,
        library: library::Library::open(config.connectors.as_deref())?.map(Arc::new),
        mcp_clients: mcp_clients::McpClients::open(config.connectors.as_deref())?.map(Arc::new),
        actions: actions::Actions::open(config.connectors.as_deref())?,
        access,
        activity: dashboard::Activity::new(),
        acks: dialog::Acknowledgements::default(),
        agents: Feed::default(),
        observer,
        watches,
        captions,
        capture: Semaphore::new(1),
        db: db.clone(),
        upstream: Providers {
            decoder,
            quick,
            config,
            client,
            search_url,
            zone,
        },
        turns: Semaphore::new(1),
        speech: Semaphore::new(1),
        firmware: Semaphore::new(1),
    });
    awareness::start(&app).await?;
    library::drain(&app).await;
    if let Some(mcp) = app.mcp_clients.clone() {
        tokio::spawn(async move {
            mcp.warm().await;
        });
    }
    briefing::start(&app, app.upstream.config.connectors.as_deref())?;
    let routes = Router::new()
        .route("/v1/audio/listen", get(listen))
        .route("/v1/audio/dialog", get(dialog_turn))
        .route("/v1/turns", post(ask))
        .route("/v1/turns/spoken", post(spoken_turn))
        .route("/v1/conversations", get(list))
        .route("/v1/conversations/{id}", get(history))
        .route("/v1/recent", get(recent::list))
        .route("/v1/awareness", get(awareness::inspect))
        .route("/v1/awareness/traces", get(conversation::traces))
        .route("/v1/awareness/inbox/{id}/ack", post(awareness::dismiss))
        .route(
            "/v1/awareness/threads/{id}",
            axum::routing::put(awareness::set_mode),
        )
        .route(
            "/v1/awareness/updates/{id}",
            axum::routing::delete(awareness::forget),
        )
        .route("/v1/status", get(status))
        .route("/v1/actions/{id}/receipt", get(actions::receipt))
        .route("/v1/actions/{id}/confirm", post(actions::confirm))
        .route("/v1/actions/{id}/cancel", post(actions::cancel))
        .route("/v1/images", get(images::list).post(images::create))
        .route("/v1/images/{id}", get(images::status))
        .route("/v1/images/{id}/png", get(images::png_file))
        .route("/v1/images/{id}/preview", get(images::preview))
        .route("/v1/dashboard", get(dashboard::overview))
        .route("/v1/dashboard/conversations", get(dashboard::threads))
        .route(
            "/v1/dashboard/conversations/{owner}/{id}",
            get(dashboard::history),
        )
        .route(
            "/v1/agents",
            get(agents)
                .put(publish)
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route("/v1/watches", get(watch::list).post(watch::create))
        .route("/v1/watches/next", get(watch::next))
        .route("/v1/watches/{id}/ack", post(watch::ack))
        .route("/v1/watches/{id}/cancel", post(watch::cancel))
        .route("/v1/agents/sessions", get(sessions))
        .route("/v1/agents/attention", get(attention))
        .route("/v1/agents/briefing", get(briefing))
        .route("/v1/firmware/cores3", get(firmware_header))
        .route("/v1/firmware/cores3/image", get(firmware_image))
        .route("/v1/audio/speech", post(speak))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route(
            "/v1/audio/transcriptions",
            post(transcribe).layer(DefaultBodyLimit::max(AUDIO_LIMIT)),
        )
        .route_layer(middleware::from_fn_with_state(app.clone(), auth))
        .merge(dashboard::assets())
        .route("/health", get(|| async { "ok" }))
        .route("/ready", get(ready))
        .with_state(app);
    let scheme = if tls.is_some() { "https" } else { "http" };
    eprintln!(
        "Familiar listening on {scheme}://{}",
        listener.local_addr()?
    );
    if let Some(tls) = tls {
        let handle = axum_server::Handle::new();
        let stopper = handle.clone();
        tokio::spawn(async move {
            shutdown().await;
            stopper.graceful_shutdown(Some(std::time::Duration::from_secs(8)));
        });
        from_tcp_rustls(listener.into_std()?, tls)?
            .handle(handle)
            .serve(routes.into_make_service())
            .await?;
    } else {
        axum::serve(listener, routes)
            .with_graceful_shutdown(shutdown())
            .await?;
    }
    db.close().await;
    Ok(())
}
