//! One short-lived, identity-bound proposal. Clicking confirm consumes it
//! before any outbound work. No timer, reconnect or replay initiates a write.
use super::{Failure, Identity, Result, Scope, Shared};
use crate::{
    Ask, Turn, dispatch,
    dispatch::workspace,
    memory,
    notes::{self, Intent, Notes},
    observer::agent_api::Client,
    store,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path as Dir,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(60);
use super::conversation::{Call, Context};
enum Draft {
    Fact(String),
    Answer(Box<crate::observer::agent_api::Choice>),
    Watches(Vec<crate::observer::Agent>),
    Image(String),
    Note(notes::Draft),
    Memory(Box<memory::Draft>),
    Dispatch(Box<dispatch::Draft>),
    Workspace(Box<workspace::Plan>),
}
impl Draft {
    fn review(&self) -> String {
        match self {
            Self::Watches(list) => format!(
                "Watch this round\n{}",
                list.iter()
                    .map(|a| format!("{} · {} / {} / {}", a.host, a.project, a.tab, a.task))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            Self::Fact(text) => format!("Save to shared SilverBullet memory?\n{text}"),
            Self::Answer(d) => d.review(),
            Self::Image(s) => format!("Generate a picture of\n{s}"),
            Self::Memory(d) => d.review(),
            Self::Note(d) => d.review(),
            Self::Dispatch(d) => d.review(),
            Self::Workspace(d) => d.review(),
        }
    }
    fn summary(&self) -> String {
        match self {
            Self::Watches(list) => format!(
                "Watch {} running {} for this round? Check the list before confirming.",
                list.len(),
                if list.len() == 1 { "agent" } else { "agents" }
            ),
            Self::Answer(_) => "Review the question and exact choice before sending.".into(),
            Self::Fact(_) => "Check this memory before saving it to SilverBullet.".into(),
            Self::Image(_) => "Check the picture description before confirming.".into(),
            Self::Memory(d) => d.summary(),
            Self::Note(d) => d.summary(),
            Self::Dispatch(d) => d.summary(),
            Self::Workspace(d) => d.summary(),
        }
    }
    fn scope(&self) -> Scope {
        match self {
            Self::Answer(_) => Scope::Questions,
            Self::Fact(_) => Scope::Memory,
            Self::Image(_) => Scope::Images,
            Self::Watches(_) => Scope::Agents,
            Self::Memory(_) => Scope::Memory,
            Self::Note(_) => Scope::Notes,
            Self::Dispatch(_) => Scope::Dispatch,
            Self::Workspace(_) => Scope::Workspace,
        }
    }
}
struct Proposal {
    conversation: String,
    edit: Option<Call>,
    turn_id: String,
    expires: Instant,
    draft: Draft,
}
impl Proposal {
    fn attach(&self, turn: &mut Turn) {
        turn.action_id = Some(self.turn_id.clone());
        turn.action_preview = Some(self.draft.review());
        turn.text = self.draft.summary();
        turn.editable = self.edit.is_some();
    }
}

type Pending = Arc<Mutex<HashMap<String, Proposal>>>;
pub(super) struct Actions {
    pub notes: Option<Notes>,
    pub dispatch: Option<Client>,
    pub workspace: Option<crate::observer::agent_api::Workspace>,
    pub existing: Option<Client>,
    pub replies: crate::observer::agent_api::Replies,
    pub assistants: Option<crate::observer::agent_api::Assistants>,
    pub questions: crate::observer::agent_api::Questions,
    pub context: Context,
    pending: Pending,
}

impl Actions {
    fn agent_api(&self, existing: bool) -> Option<&Client> {
        if existing {
            self.existing.as_ref()
        } else {
            self.dispatch.as_ref()
        }
    }
    pub fn open(dir: Option<&Dir>) -> anyhow::Result<Self> {
        let notes = if let Some(root) = dir
            && root.join("notes.origin").try_exists()?
        {
            Some(Notes::open(
                std::fs::read_to_string(root.join("notes.origin"))?.trim(),
                &root.join("notes.token"),
                &root.join("notes-ca.pem"),
            )?)
        } else {
            None
        };
        let dispatch = dir.map(Client::open).transpose()?.flatten();
        let workspace = dir
            .map(|root| crate::observer::agent_api::Workspace::open(root, dispatch.as_ref()))
            .transpose()?
            .flatten();
        Ok(Self {
            notes,
            workspace,
            existing: dir.map(Client::existing).transpose()?.flatten(),
            dispatch,
            replies: crate::observer::agent_api::Replies::open(dir)?,
            assistants: crate::observer::agent_api::Assistants::open(dir)?,
            questions: crate::observer::agent_api::Questions::open(dir)?,
            context: Context::default(),
            pending: Pending::default(),
        })
    }

    pub fn replay(&self, owner: &str, turn: &mut Turn) {
        if let Some(p) = self.pending.lock().unwrap().get(owner)
            && p.turn_id == turn.turn_id
            && Instant::now() < p.expires
        {
            p.attach(turn);
        }
    }

    pub fn remember(&self, owner: &str, turn: &mut Turn, call: Call) {
        if let Some(p) = self.pending.lock().unwrap().get_mut(owner)
            && p.turn_id == turn.turn_id
        {
            p.edit = Some(call);
            turn.editable = true;
        }
    }
    pub fn edit(&self, owner: &str, input: &Ask) -> Result<Call> {
        let mut pending = self.pending.lock().unwrap();
        if let Some(p) = pending.get(owner)
            && Some(&p.turn_id) == input.revise_id.as_ref()
            && Some(&p.conversation) == input.conversation_id.as_ref()
            && p.edit.is_some()
            && Instant::now() < p.expires
        {
            return Ok(pending.remove(owner).unwrap().edit.unwrap());
        }
        Err(Failure::NoAction)
    }
    fn take(&self, owner: &str, id: &str) -> Result<Proposal> {
        let mut pending = self.pending.lock().unwrap();
        if pending
            .get(owner)
            .is_some_and(|p| p.turn_id == id && Instant::now() < p.expires)
        {
            return Ok(pending.remove(owner).unwrap());
        }
        Err(Failure::NoAction)
    }

    fn stage(&self, owner: &str, turn: &mut Turn, draft: Draft) {
        let expires = Instant::now() + TTL;
        let p = Proposal {
            conversation: turn.conversation_id.clone(),
            edit: None,
            turn_id: turn.turn_id.clone(),
            expires,
            draft,
        };
        p.attach(turn);
        self.pending.lock().unwrap().insert(owner.into(), p);
        let pending = Arc::downgrade(&self.pending);
        let owner = owner.to_string();
        tokio::spawn(async move {
            tokio::time::sleep_until(expires.into()).await;
            if let Some(pending) = pending.upgrade() {
                let mut lock = pending.lock().unwrap();
                if lock.get(&owner).is_some_and(|p| p.expires <= expires) {
                    lock.remove(&owner);
                }
            }
        });
    }
}

pub(super) async fn fact(
    app: &super::App,
    client: &Identity,
    input: Ask,
    draft: std::result::Result<String, &str>,
) -> Result<Turn> {
    app.actions.pending.lock().unwrap().remove(&client.id);
    review(app, client, input, draft.map(Draft::Fact)).await
}
pub(super) async fn answer(
    app: &super::App,
    client: &Identity,
    input: Ask,
    choice: Option<crate::observer::agent_api::Choice>,
) -> Result<Turn> {
    app.actions.pending.lock().unwrap().remove(&client.id);
    review(
        app,
        client,
        input,
        choice.map(|q| Draft::Answer(Box::new(q))).ok_or(
            "Please ask for pending questions first, then choose one of the listed options.",
        ),
    )
    .await
}
pub(super) async fn watches(
    app: &super::App,
    client: &Identity,
    input: Ask,
    agents: Vec<crate::observer::Agent>,
) -> Result<Turn> {
    app.actions.pending.lock().unwrap().remove(&client.id);
    let draft = match agents.len() {
        0 => Err("I couldn't find a matching running agent."),
        1..=5 => Ok(Draft::Watches(agents)),
        _ => Err("I can review up to five watches at once. Which project or host?"),
    };
    review(app, client, input, draft).await
}
pub(super) async fn image(
    app: &super::App,
    client: &Identity,
    input: Ask,
    subject: String,
) -> Result<Turn> {
    if !client.can(Scope::Images) || app.renderer.is_none() {
        return Err(Failure::Forbidden);
    }
    app.actions.pending.lock().unwrap().remove(&client.id);
    if super::images::description(&format!("Draw a picture of {subject}")) != Some(subject.as_str())
    {
        return review(app, client, input, Err("What would you like a picture of?")).await;
    }
    let mut turn = review(app, client, input, Ok(Draft::Image(subject.clone()))).await?;
    if app.upstream.config.conversational {
        app.actions
            .remember(&client.id, &mut turn, Call::DraftImage { subject });
    }
    Ok(turn)
}

pub(super) async fn propose(
    app: &super::App,
    client: &Identity,
    input: Ask,
    intent: Intent,
) -> Result<Turn> {
    if !client.can(Scope::Notes) {
        return Err(Failure::Forbidden);
    }
    let service = app.actions.notes.as_ref().ok_or(Failure::Unavailable)?;
    app.actions.pending.lock().unwrap().remove(&client.id);
    let edit = match &intent {
        Intent::Create { title, content } => Some(Call::DraftNote {
            title: title.clone(),
            content: content.clone(),
            append: false,
        }),
        Intent::Append { target, content } => Some(Call::DraftNote {
            title: target.clone(),
            content: content.clone(),
            append: true,
        }),
        _ => None,
    };
    let draft = service
        .prepare(intent)
        .await
        .map(Draft::Note)
        .map_err(|e| e.message());
    let mut turn = review(app, client, input, draft).await?;
    if app.upstream.config.conversational
        && let Some(edit) = edit
    {
        app.actions.remember(&client.id, &mut turn, edit);
    }
    Ok(turn)
}
pub(super) async fn memory(
    app: &super::App,
    client: &Identity,
    input: Ask,
    intent: memory::Intent,
) -> Result<Turn> {
    if !client.can(Scope::Memory) {
        return Err(Failure::Forbidden);
    }
    let fallback = match &intent {
        memory::Intent::Read {
            project,
            handoff: false,
        } if app.library.is_some() && client.group() == "owner" => Some(project.clone()),
        _ => None,
    };
    let outcome = memory::prepare(&app.db, client.group(), intent).await;
    match outcome {
        Err(memory::Problem::Missing) if fallback.is_some() => {
            super::library::handle(app, client, input, false, fallback.unwrap()).await
        }
        Ok(memory::Prepared::Read(text)) => {
            store::create(
                &app.db,
                &client.id,
                false,
                input,
                text,
                vec![],
                store::Kind::Private,
            )
            .await
        }
        Ok(memory::Prepared::Append(intent)) => propose(app, client, input, intent).await,
        other => {
            app.actions.pending.lock().unwrap().remove(&client.id);
            let draft = match other {
                Ok(memory::Prepared::Write(d)) => Ok(Draft::Memory(Box::new(d))),
                Err(err) => Err(err.message()),
                _ => unreachable!(),
            };
            review(app, client, input, draft).await
        }
    }
}
pub(super) async fn workspace(
    app: &super::App,
    client: &Identity,
    input: Ask,
    request: std::result::Result<workspace::Request, &str>,
) -> Result<Turn> {
    if !client.can(Scope::Dispatch) {
        return Err(Failure::Forbidden);
    }
    app.actions.pending.lock().unwrap().remove(&client.id);
    let draft = match (&app.actions.workspace, &app.actions.dispatch) {
        (Some(_), Some(_)) if !client.can(Scope::Workspace) => return Err(Failure::Forbidden),
        (Some(ws), Some(api)) => match request {
            Ok(r) => workspace::prepare(ws, api, r)
                .await
                .map(|p| Draft::Workspace(Box::new(p))),
            Err(e) => Err(e),
        },
        _ => Err("Workspace creation is off. You can request an agent in an existing Side2 tab."),
    };
    review(app, client, input, draft).await
}

pub(super) async fn dispatch(
    app: &super::App,
    client: &Identity,
    input: Ask,
    intent: dispatch::Intent,
) -> Result<Turn> {
    if !client.can(Scope::Dispatch) {
        return Err(Failure::Forbidden);
    }
    app.actions.pending.lock().unwrap().remove(&client.id);
    if let dispatch::Intent::Launch {
        host,
        place,
        task,
        profile: None,
    } = &intent
        && let (Some(ws), Some(api)) = (&app.actions.workspace, &app.actions.dispatch)
        && client.can(Scope::Workspace)
        && (place.is_some()
            || host
                .as_ref()
                .is_some_and(|h| workspace::route_via_workspace(ws, api, h)))
    {
        let request = workspace::Request {
            host: host.clone(),
            in_tab: place.clone(),
            task: task.clone(),
            harness: Some("codex"),
            ..Default::default()
        };
        return workspace(app, client, input, Ok(request)).await;
    }
    let draft = match app.actions.agent_api(intent.existing()) {
        Some(api) => dispatch::prepare(api, intent)
            .await
            .map(|d| Draft::Dispatch(Box::new(d)))
            .map_err(|e| e.message()),
        None => Err("Side2 dispatch is off. Nothing was sent."),
    };
    review(app, client, input, draft).await
}
async fn review(
    app: &super::App,
    client: &Identity,
    input: Ask,
    draft: std::result::Result<Draft, &str>,
) -> Result<Turn> {
    let (draft, message) = match draft {
        Ok(draft) if draft.review().len() <= 420 => (Some(draft), ""),
        Ok(_) => (
            None,
            "That's longer than I can display for review. Please try a shorter request.",
        ),
        Err(message) => (None, message),
    };
    let mut turn = store::create(
        &app.db,
        &client.id,
        false,
        input,
        message.to_string(),
        vec![],
        store::Kind::Private,
    )
    .await?;
    if let Some(draft) = draft {
        app.actions.stage(&client.id, &mut turn, draft);
    }
    Ok(turn)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {}
pub(super) async fn confirm(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
    Json(_): Json<Decision>,
) -> Result<Json<Value>> {
    let p = app.actions.take(&client.id, &id)?;
    if !client.can(p.draft.scope()) {
        return Err(Failure::Forbidden);
    }
    let outcome = match p.draft {
        Draft::Fact(text) => super::library::save(&app, &id, &text).await?,
        Draft::Answer(choice) => match app.actions.questions.answer(&choice, &id).await {
            Ok(()) => json!({"state":"answered","text":"Sent your answer to Side2."}),
            Err(e) => {
                json!({"state":if e==crate::observer::agent_api::Problem::Uncertain{"uncertain"}else{"failed"},"text":e.message()})
            }
        },
        Draft::Watches(list) => {
            let inbox = app.watches.as_ref().ok_or(Failure::Unavailable)?;
            match inbox.watch_many(client.group(), &list).await {
                Ok(ids) => {
                    json!({"state":"watching","watch_ids":ids,"text":"Watching the selected rounds."})
                }
                Err(_) => {
                    json!({"state":"failed","text":"An agent changed or the watch list is full. No new watches were added."})
                }
            }
        }
        Draft::Image(subject) => {
            let renderer = app.renderer.as_ref().ok_or(Failure::Unavailable)?;
            let ask = Ask {
                revise_id: None,
                text: format!("Draw a picture of {subject}"),
                conversation_id: None,
                request_id: None,
            };
            let queued = store::create(
                &app.db,
                &client.id,
                false,
                ask,
                "I've queued your picture.".into(),
                vec![],
                store::Kind::Image,
            )
            .await?;
            renderer.wake();
            json!({"state":"queued","text":queued.text,"image_id":queued.image_id})
        }
        Draft::Memory(draft) => {
            match memory::execute(&app.db, client.group(), &client.id, &draft).await {
                Ok(data) => data,
                Err(e) => json!({"state":"failed","text":e.message()}),
            }
        }
        Draft::Note(note) => {
            let notes = app.actions.notes.as_ref().ok_or(Failure::Unavailable)?;
            match notes.execute(&note, &id).await {
                Ok(receipt) => {
                    json!({"state":"saved","text":"Saved to Switchyard.","note_id":receipt.id})
                }
                Err(err) => json!({"state":"failed","text":err.message()}),
            }
        }
        Draft::Workspace(plan) => {
            let ws = app.actions.workspace.as_ref().ok_or(Failure::Unavailable)?;
            let api = app.actions.dispatch.as_ref().ok_or(Failure::Unavailable)?;
            match workspace::execute(&app.db, ws, api, &client.id, &plan, &id).await {
                Ok(v) => v,
                Err(e) => {
                    json!({"state":if matches!(e,dispatch::Problem::Storage){"uncertain"}else{"failed"},"action_id":id,"text":e.message()})
                }
            }
        }
        Draft::Dispatch(draft) => {
            let api = app
                .actions
                .agent_api(draft.existing())
                .ok_or(Failure::Unavailable)?;
            match dispatch::execute(&app.db, api, &client.id, &draft, &id).await {
                Ok(data) => data,
                Err(err) => {
                    json!({"state":if matches!(err,dispatch::Problem::Storage){"uncertain"}else{"failed"},"action_id":id,"text":err.message()})
                }
            }
        }
    };
    Ok(Json(outcome))
}
pub(super) async fn receipt(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    if client.can(Scope::Workspace)
        && let Some(v) = workspace::lookup(&app.db, &client.id, &id)
            .await
            .map_err(|_| Failure::Database)?
    {
        return Ok(Json(v));
    }
    let existing = dispatch::is_existing(&app.db, &client.id, &id)
        .await
        .map_err(|_| Failure::Database)?;
    let api = app
        .actions
        .agent_api(existing)
        .ok_or(Failure::Unavailable)?;
    Ok(Json(
        dispatch::lookup(&app.db, api, &client.id, &id)
            .await
            .map_err(|_| Failure::Database)?
            .ok_or(Failure::NoAction)?,
    ))
}
pub(super) async fn cancel(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
    Json(_): Json<Decision>,
) -> Result<Json<Value>> {
    app.actions.take(&client.id, &id)?;
    Ok(Json(json!({"state":"cancelled","text":"Cancelled."})))
}
