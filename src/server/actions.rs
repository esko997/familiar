//! One short-lived, identity-bound proposal. Clicking confirm consumes it
//! before any outbound work. No timer, reconnect or replay initiates a write.
use super::{Failure, Identity, Result, Scope, Shared};
use crate::{
    Ask, Turn,
    notes::{Draft, Intent, Notes},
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
struct Proposal {
    turn_id: String,
    expires: Instant,
    note: Draft,
}
impl Proposal {
    fn attach(&self, turn: &mut Turn) {
        turn.action_id = Some(self.turn_id.clone());
        turn.action_preview = Some(self.note.review());
        turn.text = self.note.summary();
    }
}

type Pending = Arc<Mutex<HashMap<String, Proposal>>>;
pub(super) struct Actions {
    pub notes: Option<Notes>,
    pending: Pending,
}

impl Actions {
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

    fn stage(&self, owner: &str, turn: &mut Turn, note: Draft) {
        let expires = Instant::now() + TTL;
        let p = Proposal {
            turn_id: turn.turn_id.clone(),
            expires,
            note,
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
    let (draft, message) = match service.prepare(intent).await {
        Ok(draft) if draft.review().len() <= 420 => (Some(draft), ""),
        Ok(_) => (
            None,
            "That's longer than I can display for review. Please try a shorter note.",
        ),
        Err(err) => (None, err.message()),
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
    let notes = app.actions.notes.as_ref().ok_or(Failure::Unavailable)?;
    Ok(Json(match notes.execute(&p.note, &id).await {
        Ok(receipt) => json!({"state":"saved","text":"Saved to Switchyard.","note_id":receipt.id}),
        Err(err) => json!({"state":"failed","text":err.message()}),
    }))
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
