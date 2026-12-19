//! Reserve each RPC identity before contacting Side2. A missing reply or
//! interrupted process leaves a request ID that can only be queried, never
//! replayed. Persist no task text, agent response, or session reference.
use super::{Client, Draft, Problem, Snapshot, Target, api, prepare, ready};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

impl From<sqlx::Error> for Problem {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

pub async fn migrate(db: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS dispatch_receipts (
        action_id TEXT PRIMARY KEY NOT NULL,
        owner TEXT NOT NULL,
        host TEXT NOT NULL,
        epoch TEXT NOT NULL,
        launch_request_id TEXT UNIQUE,
        message_request_id TEXT UNIQUE,
        session_id TEXT,
        wants_task INTEGER NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('launching','messaging','launched','submitted','failed')),
        created INTEGER NOT NULL DEFAULT (unixepoch())
    )").execute(db).await?;
    Ok(())
}

struct Record {
    id: String,
    host: String,
    epoch: String,
    launch: Option<String>,
    message: Option<String>,
    session: Option<String>,
    wants_task: bool,
    state: String,
}

impl Record {
    fn result(&self) -> Value {
        let (state, text) = match self.state.as_str() {
            "launched" if self.wants_task => (
                "launched",
                format!(
                    "Launched{}. No task was submitted. Send a separate message when ready.",
                    self.session
                        .as_ref()
                        .map(|s| format!(" session {s}"))
                        .unwrap_or_default()
                ),
            ),
            "launched" => ("launched", "Side2 launched the agent shell.".into()),
            "submitted" => (
                "submitted",
                "Side2 submitted the message. Delivery and completion are unverified.".into(),
            ),
            "failed" => ("failed", "Side2 did not accept that action.".into()),
            _ => (
                "uncertain",
                "No verified receipt. Check the action before trying again.".into(),
            ),
        };
        json!({"action_id":self.id,"host":self.host,"epoch":self.epoch,
               "launch_request_id":self.launch,"message_request_id":self.message,
               "session_id":self.session,"state":state,"text":text})
    }
}

// An INSERT is the single-use gate, including concurrent confirmations or
// a caller presenting the same confirmed action again after a restart.
async fn reserve(db: &SqlitePool, owner: &str, draft: &Draft, id: &str) -> Result<bool, Problem> {
    let (launch, message, session, state) = match &draft.target {
        Target::Launch { .. } => (Some(format!("launch-{id}")), None, None, "launching"),
        Target::Message { session_id, .. } => (
            None,
            Some(if draft.existing() {
                format!("existing-{id}")
            } else {
                format!("message-{id}")
            }),
            Some(session_id),
            "messaging",
        ),
    };
    let n = sqlx::query(
        "INSERT INTO dispatch_receipts
      (action_id,owner,host,epoch,launch_request_id,message_request_id,session_id,wants_task,state)
      VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(action_id) DO NOTHING",
    )
    .bind(id)
    .bind(owner)
    .bind(&draft.host)
    .bind(&draft.epoch)
    .bind(launch)
    .bind(message)
    .bind(session)
    .bind(draft.text().is_some())
    .bind(state)
    .execute(db)
    .await?;
    Ok(n.rows_affected() == 1)
}

async fn read(db: &SqlitePool, owner: &str, id: &str) -> Result<Option<Record>, Problem> {
    let row = sqlx::query("SELECT * FROM dispatch_receipts WHERE owner=? AND action_id=?")
        .bind(owner)
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.map(|r| {
        Ok(Record {
            id: r.try_get("action_id")?,
            host: r.try_get("host")?,
            epoch: r.try_get("epoch")?,
            launch: r.try_get("launch_request_id")?,
            message: r.try_get("message_request_id")?,
            session: r.try_get("session_id")?,
            wants_task: r.try_get("wants_task")?,
            state: r.try_get("state")?,
        })
    })
    .transpose()
}

async fn finish(
    db: &SqlitePool,
    record: &Record,
    state: &str,
    session: Option<&str>,
) -> Result<(), Problem> {
    sqlx::query(
        "UPDATE dispatch_receipts SET state=?,session_id=COALESCE(?,session_id)
                 WHERE action_id=? AND state=?",
    )
    .bind(state)
    .bind(session)
    .bind(&record.id)
    .bind(&record.state)
    .execute(db)
    .await?;
    Ok(())
}

fn matches_receipt(record: &Record, r: &api::Receipt) -> bool {
    if record.host != r.host {
        return false;
    }
    match record.state.as_str() {
        "launching" => record.launch.as_ref() == Some(&r.request_id) && r.status == "launched",
        "messaging" => {
            record.message.as_ref() == Some(&r.request_id)
                && r.status == "submitted"
                && (r.session_id.is_none() || r.session_id == record.session)
        }
        _ => false,
    }
}

async fn result(db: &SqlitePool, owner: &str, id: &str) -> Result<Value, Problem> {
    Ok(read(db, owner, id).await?.ok_or(Problem::Storage)?.result())
}

pub async fn is_existing(db: &SqlitePool, owner: &str, id: &str) -> Result<bool, Problem> {
    Ok(read(db, owner, id)
        .await?
        .and_then(|r| r.message)
        .is_some_and(|key| key.starts_with("existing-")))
}

pub async fn lookup(
    db: &SqlitePool,
    api: &Client,
    owner: &str,
    id: &str,
) -> Result<Option<Value>, Problem> {
    let Some(record) = read(db, owner, id).await? else {
        return Ok(None);
    };
    let pending = match record.state.as_str() {
        "launching" => record.launch.as_ref(),
        "messaging" => record.message.as_ref(),
        _ => None,
    };
    if let Some(request_id) = pending
        && let Ok(r) = api.request_get(&record.host, request_id).await
        && r.host == record.host
        && r.request_id == *request_id
    {
        if r.status == "rejected" {
            let status = if record.state == "messaging" && record.launch.is_some() {
                "launched"
            } else {
                "failed"
            };
            finish(db, &record, status, None).await?;
        } else if matches_receipt(&record, &r) {
            finish(db, &record, &r.status, r.session_id.as_deref()).await?;
        }
        return Ok(Some(result(db, owner, id).await?));
    }
    Ok(Some(record.result()))
}

// Never pick the newest shell, the focused shell, or an agent with a similar
// name. Only the exact newly created, owned, ready session can get the task.
fn same_launch(snapshot: &Snapshot, epoch: &str, space: &str, tab: &str, r: &api::Receipt) -> bool {
    let (Some(id), Some(reference)) = (&r.session_id, &r.session_ref) else {
        return false;
    };
    snapshot.host == r.host
        && snapshot.epoch == epoch
        && snapshot.sessions.iter().any(|s| {
            s.session_id == *id
                && s.session_ref == *reference
                && s.space_id == space
                && s.tab_id == tab
                && s.owned
                && s.round_id.is_none()
                && ready(s)
        })
}

/// The harness can take a moment to display its initial prompt. Re-read
/// metadata only. Never wait through an active task or permission request.
pub(super) async fn await_ready(
    api: &Client,
    epoch: &str,
    space: &str,
    tab: &str,
    receipt: &api::Receipt,
) -> bool {
    let check = async {
        for attempt in 0..=6 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await
            }
            let Ok(view) = api.snapshot(&receipt.host).await else {
                return false;
            };
            if same_launch(&view, epoch, space, tab, receipt) {
                return true;
            }
            if view.epoch != epoch
                || view.sessions.iter().any(|s| {
                    Some(&s.session_id) == receipt.session_id.as_ref()
                        && (Some(&s.session_ref) != receipt.session_ref.as_ref()
                            || !s.owned
                            || !s.alive
                            || s.needs_input
                            || s.space_id != space
                            || s.tab_id != tab
                            || s.round_id.is_some()
                            || !matches!(s.state.as_str(), "idle" | "unknown"))
                })
            {
                return false;
            }
        }
        false
    };
    tokio::time::timeout(std::time::Duration::from_secs(4), check)
        .await
        .unwrap_or(false)
}

async fn complete(
    db: &SqlitePool,
    record: &Record,
    reply: Result<api::Receipt, api::Problem>,
) -> Result<(), Problem> {
    match reply {
        Ok(r) if matches_receipt(record, &r) => {
            finish(db, record, &r.status, r.session_id.as_deref()).await?
        }
        Err(
            api::Problem::Denied
            | api::Problem::Missing
            | api::Problem::Invalid
            | api::Problem::Unsupported,
        ) => {
            // A rejected first message does not undo a successful launch.
            let state = if record.state == "messaging" && record.launch.is_some() {
                "launched"
            } else {
                "failed"
            };
            finish(db, record, state, None).await?;
        }
        // A conflicting, uncertain or malformed receipt requires reconciliation.
        _ => {}
    }
    Ok(())
}

pub async fn execute(
    db: &SqlitePool,
    api: &Client,
    owner: &str,
    draft: &Draft,
    id: &str,
) -> Result<Value, Problem> {
    if let Some(record) = read(db, owner, id).await? {
        return Ok(record.result());
    }
    if prepare(api, draft.intent.clone()).await? != *draft {
        return Err(Problem::Changed);
    }
    if !reserve(db, owner, draft, id).await? {
        return result(db, owner, id).await;
    }
    let mut record = read(db, owner, id).await?.ok_or(Problem::Storage)?;
    let (session, reference) = match &draft.target {
        Target::Message {
            session_id,
            session_ref,
            ..
        } => (session_id.clone(), session_ref.clone()),
        Target::Launch { profile, .. } => {
            let reply = api
                .launch(
                    &draft.host,
                    &draft.epoch,
                    &draft.place.space_id,
                    &draft.place.tab_id,
                    profile,
                    record.launch.as_deref().ok_or(Problem::Storage)?,
                )
                .await;
            let send = if draft.text().is_some()
                && let Ok(r) = &reply
                && matches_receipt(&record, r)
            {
                await_ready(
                    api,
                    &draft.epoch,
                    &draft.place.space_id,
                    &draft.place.tab_id,
                    r,
                )
                .await
            } else {
                false
            };
            if !send {
                complete(db, &record, reply).await?;
                return result(db, owner, id).await;
            }
            let launched = reply?;
            let session = launched.session_id.ok_or(Problem::Changed)?;
            let reference = launched.session_ref.ok_or(Problem::Changed)?;
            let message = format!("message-{id}");
            let next = sqlx::query(
                "UPDATE dispatch_receipts SET state='messaging',session_id=?,message_request_id=?
                                 WHERE action_id=? AND state='launching'",
            )
            .bind(&session)
            .bind(&message)
            .bind(id)
            .execute(db)
            .await?;
            // A simultaneous receipt lookup may already have closed the action.
            if next.rows_affected() != 1 {
                return result(db, owner, id).await;
            }
            record.state = "messaging".into();
            record.message = Some(message);
            record.session = Some(session.clone());
            (session, reference)
        }
    };
    let reply = api
        .message(
            &draft.host,
            &draft.epoch,
            &session,
            &reference,
            draft.text().ok_or(Problem::Invalid)?,
            record.message.as_deref().ok_or(Problem::Storage)?,
        )
        .await;
    complete(db, &record, reply).await?;
    result(db, owner, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::{
        parse, select,
        tests::{LAUNCH, sample},
    };

    #[tokio::test]
    async fn single_use_and_scoped_receipts() {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        let mut snapshot = sample();
        snapshot.sessions[0].owned = false;
        let draft = select(&snapshot, parse(LAUNCH).unwrap(), None).unwrap();
        assert!(reserve(&db, "owner", &draft, "test-id").await.unwrap());
        migrate(&db).await.unwrap();
        assert!(!reserve(&db, "owner", &draft, "test-id").await.unwrap());
        assert!(read(&db, "another", "test-id").await.unwrap().is_none());
        let record = read(&db, "owner", "test-id").await.unwrap().unwrap();
        assert_eq!(record.result()["state"], "uncertain");
        let mut receipt = api::Receipt {
            host: "hub".into(),
            request_id: "launch-test-id".into(),
            status: "launched".into(),
            session_id: Some("9".into()),
            session_ref: Some("not-for-display".into()),
        };
        assert!(matches_receipt(&record, &receipt));
        assert!(!same_launch(
            &snapshot,
            &draft.epoch,
            &draft.place.space_id,
            &draft.place.tab_id,
            &receipt
        ));
        snapshot.sessions[0].owned = true;
        assert!(same_launch(
            &snapshot,
            &draft.epoch,
            &draft.place.space_id,
            &draft.place.tab_id,
            &receipt
        ));
        snapshot.sessions[0].session_ref = "different".into();
        assert!(!same_launch(
            &snapshot,
            &draft.epoch,
            &draft.place.space_id,
            &draft.place.tab_id,
            &receipt
        ));
        receipt.host = "not-hub".into();
        assert!(!matches_receipt(&record, &receipt));
        receipt.host = "hub".into();
        complete(&db, &record, Ok(receipt)).await.unwrap();
        let value = result(&db, "owner", "test-id").await.unwrap();
        assert!(!value.to_string().contains("FOOBAR"));
        assert!(!value.to_string().contains("not-for-display"));
        assert_eq!(value["state"], "launched");
        assert!(value["message_request_id"].is_null());
    }
}
