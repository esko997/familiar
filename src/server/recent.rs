//! A paired speaker can resume one recent text conversation by explicit
//! request. Keep the source on its original identity, with a time-bound
//! pointer on the receiving thread. Never copy credentials, image prompts,
//! private actions or agent status into the answer model's context.
use super::{App, Failure, Identity, Result, Shared};
use crate::{Ask, Turn, store};
use axum::{Extension, Json, extract::State};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

pub(super) fn command(text: &str) -> Option<bool> {
    let lower = text
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase();
    let s = lower.strip_prefix("please ").unwrap_or(&lower);
    match s {
        "continue our last conversation"
        | "resume our last conversation"
        | "continue my last conversation"
        | "pick up where we left off"
        | "resume the last conversation" => Some(true),
        "what were we talking about"
        | "what did we last talk about"
        | "what was our last conversation"
        | "what did we talk about last"
        | "what did we discuss last" => Some(false),
        _ => None,
    }
}

async fn recent(
    db: &SqlitePool,
    owner: &str,
    other: Option<&str>,
    peer: Option<&str>,
) -> Result<Vec<Value>> {
    // Explicit peers get ordinary chat only. Preserve the older owner pair's
    // status access and exclude follow-ups resumed from a third identity.
    let rows = sqlx::query(
        "SELECT owner,id,prompt,answer,created,is_status FROM turns
         WHERE owner IN (?1,?2,?3) AND created>=unixepoch()-86400
         AND (is_status=0 OR (?2 IS NOT NULL AND owner IN (?1,?2)))
         AND NOT EXISTS(
             SELECT 1 FROM handoffs h
             JOIN turns marker ON marker.id=h.turn_id
             JOIN turns src ON src.id=h.source
             WHERE marker.thread=turns.thread AND marker.seq<turns.seq
               AND turns.owner<>?1 AND src.owner NOT IN (?1,turns.owner))
         AND NOT EXISTS(SELECT 1 FROM private_turns WHERE turn_id=turns.id)
         AND NOT EXISTS(SELECT 1 FROM image_jobs WHERE turn_id=turns.id)
         ORDER BY seq DESC LIMIT 12",
    )
    .bind(owner)
    .bind(other)
    .bind(peer)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(json!({
                "owner":r.try_get::<&str,_>("owner")?,
                "turn_id":r.try_get::<&str,_>("id")?,
                "user":r.try_get::<&str,_>("prompt")?,
                "assistant":r.try_get::<&str,_>("answer")?,
                "created_at":r.try_get::<i64,_>("created")?,
                "agent_status":r.try_get::<bool,_>("is_status")?
            }))
        })
        .collect()
}

pub(super) async fn list(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    let other = app.access.partner(&client).ok_or(Failure::Forbidden)?;
    let rows = recent(&app.db, &client.id, Some(other), None).await?;
    Ok(Json(json!({"hours":24,"turns":rows})))
}

pub(super) async fn reply(app: &App, client: &Identity, input: Ask, resume: bool) -> Result<Turn> {
    let other = app.access.partner(client);
    let peer = app.access.companion(client);
    if other.is_none() && peer.is_none() {
        return Err(Failure::Forbidden);
    }
    let recent = recent(&app.db, &client.id, other, peer).await?;
    let chat = recent.iter().filter(|t| t["agent_status"] == false);
    // For a handoff prefer the paired client's most recent discussion.
    let row = if resume {
        chat.clone().find(|t| t["owner"] != client.id)
    } else {
        None
    }
    .or_else(|| chat.clone().next());
    let Some(r) = row else {
        return store::create(
            &app.db,
            &client.id,
            false,
            input,
            "I couldn't find a recent conversation to pick up.".into(),
            vec![],
            store::Kind::Private,
        )
        .await;
    };
    let excerpt = r["user"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(150)
        .collect::<String>();
    let (kind, text) = if resume {
        let id = r["turn_id"].as_str().ok_or(Failure::Database)?.to_owned();
        (
            store::Kind::Resume(id),
            format!("You asked, “{excerpt}” We can pick up there."),
        )
    } else {
        (
            store::Kind::Private,
            format!("The last question was “{excerpt}”"),
        )
    };
    store::create(&app.db, &client.id, false, input, text, vec![], kind).await
}

/// Use only an explicit resume marker among the last eight exchanges.
/// Re-check both membership and recency before every use.
pub(super) async fn context(app: &App, client: &Identity, history: &mut Vec<Value>) -> Result<()> {
    let other = app.access.partner(client);
    let peer = app.access.companion(client);
    if other.is_none() && peer.is_none() {
        return Ok(());
    }
    if !history.iter().any(|t| t["private"] == true) {
        return Ok(());
    }
    let ids = history
        .iter()
        .filter_map(|t| t["turn_id"].as_str())
        .collect::<Vec<_>>();
    let Some((marker, source)) = sqlx::query_as::<_, (String, String)>(
        "SELECT r.turn_id,r.source FROM handoffs r JOIN turns t ON t.id=r.turn_id
        WHERE t.owner=? AND t.id IN (SELECT value FROM json_each(?)) ORDER BY t.seq DESC LIMIT 1",
    )
    .bind(&client.id)
    .bind(json!(ids).to_string())
    .fetch_optional(&app.db)
    .await?
    else {
        return Ok(());
    };
    let Some(index) = ids.iter().position(|id| *id == marker) else {
        return Ok(());
    };
    let recent = recent(&app.db, &client.id, other, peer).await?;
    let Some(idx) = recent
        .iter()
        .position(|t| t["turn_id"] == source && t["agent_status"] == false)
    else {
        return Ok(());
    };
    let source_thread: String = sqlx::query_scalar("SELECT thread FROM turns WHERE id=?")
        .bind(&source)
        .fetch_one(&app.db)
        .await?;
    let allowed: Vec<_> = recent
        .iter()
        .skip(idx)
        .filter(|r| r["agent_status"] == false)
        .map(|r| &r["turn_id"])
        .collect();
    let rows:Vec<(String,String)>=sqlx::query_as("SELECT prompt,answer FROM turns WHERE thread=? AND owner=? AND id IN (SELECT value FROM json_each(?)) ORDER BY seq DESC LIMIT 6")
        .bind(source_thread).bind(recent[idx]["owner"].as_str()).bind(json!(allowed).to_string()).fetch_all(&app.db).await?;
    history.splice(
        ..=index,
        rows.into_iter()
            .rev()
            .map(|(user, assistant)| json!({"user":user,"assistant":assistant})),
    );
    Ok(())
}
