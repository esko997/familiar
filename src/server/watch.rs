//! One-shot subscriptions are local to the authenticated caller. None of
//! these handlers acknowledge prompts or change the watched session.
use super::{App, Failure, Identity, Result, Scope, Shared, actions::Decision};
use crate::{Ask, Turn, store, watches::Watches};
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    target: String,
}

fn inbox(app: &App) -> Result<&Watches> {
    app.watches.as_ref().ok_or(Failure::Unavailable)
}

async fn register(app: &App, owner: &str, target: &str) -> Result<Value> {
    if target.trim().is_empty() || target.len() > 256 {
        return Err(Failure::BadInput);
    }
    let inbox = inbox(app)?;
    let Some(snapshot) = app.sessions() else {
        return Ok(json!({"text":"I can't get a fresh Side2 update. No watch was set."}));
    };
    let matches = crate::agents::targets(&snapshot, target);
    let agent = match matches.as_slice() {
        [] => {
            return Ok(
                json!({"text":"I couldn't match a Side2 agent. Please say its exact shell name."}),
            );
        }
        [a] => *a,
        _ => {
            return Ok(
                json!({"text":"I found multiple Side2 agents. Please add a host, project, or tab."}),
            );
        }
    };
    if agent.state != "working" {
        return Ok(
            json!({"text":format!("{} on {} reports {}. I can watch a running round only.",agent.task,agent.host,agent.state)}),
        );
    }
    match inbox.watch(owner, agent).await {
        Ok(id) => Ok(
            json!({"watch_id":id,"text":format!("I'll watch {} on {} and leave a notification when its status changes.",agent.task,agent.host)}),
        ),
        Err(_) => Ok(
            json!({"text":"I couldn't start that watch. Check the agent status and your watch list."}),
        ),
    }
}

pub(super) async fn spoken(app: &App, client: &Identity, input: Ask, target: &str) -> Result<Turn> {
    if !client.can(Scope::Agents) {
        return Err(Failure::Forbidden);
    }
    if !target.is_empty() {
        return propose(app, client, input, target, false).await;
    }
    let data = combined(app, client).await?;
    let kind = if data["watches"][0]["thread"].is_string() {
        store::Kind::Private
    } else {
        store::Kind::Chat
    };
    store::create(
        &app.db,
        &client.id,
        true,
        input,
        data["text"].as_str().ok_or(Failure::Database)?.into(),
        vec![],
        kind,
    )
    .await
}

pub(super) async fn propose(
    app: &App,
    client: &Identity,
    input: Ask,
    target: &str,
    group: bool,
) -> Result<Turn> {
    if !client.can(Scope::Agents) {
        return Err(Failure::Forbidden);
    }
    inbox(app)?;
    let mut list = vec![];
    if let Some(s) = app.sessions() {
        let matches = if group {
            crate::agents::group_targets(&s, target)
        } else {
            crate::agents::targets(&s, target)
        };
        if !group && matches.len() > 1 {
            return store::create(
                &app.db,
                &client.id,
                true,
                input,
                "Several agents match. Which host or project?".into(),
                vec![],
                store::Kind::Private,
            )
            .await;
        }
        list.extend(
            matches
                .into_iter()
                .filter(|a| a.state == "working" && a.round_end.is_none())
                .cloned(),
        );
    }
    super::actions::watches(app, client, input, list).await
}

pub(super) async fn create(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Json(r): Json<Request>,
) -> Result<Json<Value>> {
    Ok(Json(register(&app, client.group(), &r.target).await?))
}
pub(super) async fn list(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    Ok(Json(combined(&app, &client).await?))
}

async fn combined(app: &App, client: &Identity) -> Result<Value> {
    let mut data = inbox(app)?
        .list(client.group())
        .await
        .map_err(|_| Failure::Database)?;
    let notices = super::awareness::notices(app, client, "notify").await?;
    if !notices.is_empty() {
        let count = data["pending"].as_u64().unwrap_or_default() as usize;
        data["pending"] = json!(count + notices.len());
        if count == 0 {
            data["text"] = notices[0]["text"].clone();
        }
        data["watches"]
            .as_array_mut()
            .ok_or(Failure::Database)?
            .splice(count..count, notices);
    }
    Ok(data)
}
pub(super) async fn next(state: State<Shared>, client: Extension<Identity>) -> Result<Json<Value>> {
    let Json(data) = list(state, client).await?;
    let first = &data["watches"][0];
    Ok(Json(if first["state"] == "pending" {
        json!({"watch_id":first["watch_id"],"text":first["text"]})
    } else {
        json!({"text":"No notifications."})
    }))
}
pub(super) async fn ack(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
    Json(_): Json<Decision>,
) -> Result<Json<Value>> {
    if !super::awareness::acknowledge(&app, &client, &id, "notify").await?
        && !inbox(&app)?
            .ack(client.group(), &id)
            .await
            .map_err(|_| Failure::Database)?
    {
        return Err(Failure::NoWatch);
    }
    Ok(Json(json!({"text":"Acknowledged."})))
}
pub(super) async fn cancel(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
    Json(_): Json<Decision>,
) -> Result<Json<Value>> {
    if !inbox(&app)?
        .cancel(client.group(), &id)
        .await
        .map_err(|_| Failure::Database)?
    {
        return Err(Failure::NoWatch);
    }
    Ok(Json(json!({"text":"Watch cancelled."})))
}
