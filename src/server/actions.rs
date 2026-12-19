//! One short-lived, identity-bound proposal. Clicking confirm consumes it
//! before any outbound work. No timer, reconnect or replay initiates a write.
use super::{Failure, Identity, Result, Scope, Shared};
use crate::{
    Ask, Turn, dispatch, memory,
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
enum Draft {
    Note(notes::Draft),
    Memory(Box<memory::Draft>),
    Dispatch(Box<dispatch::Draft>),
}
impl Draft {
    fn review(&self) -> String {
        match self {
            Self::Memory(d) => d.review(),
            Self::Note(d) => d.review(),
            Self::Dispatch(d) => d.review(),
        }
    }
    fn summary(&self) -> String {
        match self {
            Self::Memory(d) => d.summary(),
            Self::Note(d) => d.summary(),
            Self::Dispatch(d) => d.summary(),
        }
    }
    fn scope(&self) -> Scope {
        match self {
            Self::Memory(_) => Scope::Memory,
            Self::Note(_) => Scope::Notes,
            Self::Dispatch(_) => Scope::Dispatch,
        }
    }
}
struct Proposal {
    turn_id: String,
    expires: Instant,
    draft: Draft,
}
impl Proposal {
    fn attach(&self, turn: &mut Turn) {
        turn.action_id = Some(self.turn_id.clone());
        turn.action_preview = Some(self.draft.review());
        turn.text = self.draft.summary();
    }
}

type Pending = Arc<Mutex<HashMap<String, Proposal>>>;
pub(super) struct Actions {
    pub notes: Option<Notes>,
    pub dispatch: Option<Client>,
    pub existing: Option<Client>,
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
        Ok(Self {
            notes,
            existing: dir.map(Client::existing).transpose()?.flatten(),
            dispatch: dir.map(Client::open).transpose()?.flatten(),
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
    let draft = service
        .prepare(intent)
        .await
        .map(Draft::Note)
        .map_err(|e| e.message());
    review(app, client, input, draft).await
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
    let outcome = memory::prepare(&app.db, client.group(), intent).await;
    match outcome {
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
