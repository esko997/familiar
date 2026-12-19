//! Workspace RPC correlation IDs are not idempotency keys. Persist the
//! pending step *before* sending it. No recovery path repeats a write.
use super::super::receipts::await_ready;
use super::{Client, Launch, Plan, Problem, Snapshot, Workspace, api, prepare};
use serde_json::{Value, json};
use sqlx::SqlitePool;

pub async fn migrate(db: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS workspace_receipts (
        action_id TEXT PRIMARY KEY, owner TEXT NOT NULL, result TEXT NOT NULL,
        created INTEGER NOT NULL DEFAULT (unixepoch()))",
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn lookup(db: &SqlitePool, owner: &str, id: &str) -> Result<Option<Value>, Problem> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT result FROM workspace_receipts WHERE action_id=? AND owner=?")
            .bind(id)
            .bind(owner)
            .fetch_optional(db)
            .await?;
    value
        .map(|s| serde_json::from_str(&s).map_err(|_| Problem::Storage))
        .transpose()
}

struct Progress<'a> {
    db: &'a SqlitePool,
    id: &'a str,
    plan: &'a Plan,
    space: Option<String>,
    tab: Option<String>,
    session: Option<String>,
    done: Vec<&'static str>,
    pending: Option<&'static str>,
}
impl Progress<'_> {
    fn result(&self, state: &str, text: &str) -> Value {
        json!({"state":state,"text":text,"action_id":self.id,"host":self.plan.host,
               "space_id":self.space,"tab_id":self.tab,"session_id":self.session,
               "completed":self.done,"pending":self.pending})
    }
    async fn save(&self, value: &Value) -> Result<(), Problem> {
        let update = sqlx::query("UPDATE workspace_receipts SET result=? WHERE action_id=?")
            .bind(value.to_string())
            .bind(self.id)
            .execute(self.db)
            .await?;
        if update.rows_affected() != 1 {
            return Err(Problem::Storage);
        }
        Ok(())
    }
    async fn begin(&mut self, step: &'static str) -> Result<(), Problem> {
        self.pending = Some(step);
        self.save(&self.result(
            "uncertain",
            &format!("Check Side2 before retrying. Unverified step: {step}."),
        ))
        .await
    }
    async fn finish(&mut self) -> Result<(), Problem> {
        self.done.push(self.pending.take().ok_or(Problem::Storage)?);
        self.save(&self.result(
            "partial",
            "Some steps completed. Check Side2 before retrying.",
        ))
        .await
    }
    fn verify(&self, view: &Snapshot) -> Result<(), Problem> {
        let p = self.plan;
        if view.host != p.host
            || view.epoch != p.epoch
            || view.daemon_id != p.daemon
            || !view
                .spaces
                .iter()
                .any(|s| Some(&s.space_id) == self.space.as_ref() && s.name == p.space.name)
            || self.tab.as_ref().is_some_and(|id| {
                !view.tabs.iter().any(|t| {
                    &t.tab_id == id
                        && Some(&t.space_id) == self.space.as_ref()
                        && p.tab.as_ref().is_some_and(|tab| tab.name == t.title)
                })
            })
        {
            return Err(Problem::Changed);
        }
        Ok(())
    }

    async fn run(&mut self, ws: &Workspace, api: &Client) -> Result<Value, Problem> {
        let p = self.plan;
        let host = &p.host;
        let r = &p.request;
        let task = r.task.as_deref();
        if self.space.is_none() {
            self.begin("create space").await?;
            self.space = Some(ws.create_space(host, &p.space.name).await?);
            self.finish().await?;
            self.verify(&ws.snapshot(host).await?)?;
        }
        let Some(tab) = &p.tab else {
            return Ok(self.result("created", "Space created."));
        };
        let space = self.space.clone().ok_or(Problem::Changed)?;
        let name = r.name.as_deref().or(r.harness);
        if matches!(p.launch, Some(Launch::Direct { .. })) {
            let harness = r.harness.ok_or(Problem::Invalid)?;
            self.begin("start agent").await?;
            self.session = Some(
                ws.start(
                    host,
                    harness,
                    task,
                    self.tab.as_deref().map(|id| (id, name.unwrap_or(harness))),
                )
                .await?,
            );
            self.finish().await?;
        }
        if self.tab.is_none() {
            self.begin("create tab").await?;
            self.tab = Some(
                ws.create_tab(host, &space, &tab.name, self.session.as_deref().zip(name))
                    .await?,
            );
            self.finish().await?;
        }
        let tid = self.tab.clone().ok_or(Problem::Changed)?;
        let view = ws.snapshot(host).await?;
        self.verify(&view)?;
        match &p.launch {
            None => Ok(self.result("created", "Side2 workspace changes saved.")),
            Some(Launch::Direct { .. }) => {
                if !view.sessions.iter().any(|s| {
                    Some(&s.session_id) == self.session.as_ref()
                        && s.alive
                        && s.space_id == space
                        && s.tab_id == tid
                        && Some(s.name.as_str()) == name
                }) {
                    return Err(Problem::Changed);
                }
                Ok(self.result(
                    "launched",
                    if task.is_some() {
                        "Agent started with the task. Check Side2 for prompts."
                    } else {
                        "Agent started."
                    },
                ))
            }
            Some(Launch::Profile { id, .. }) => {
                self.begin("launch profile").await?;
                let reply = api
                    .launch(
                        host,
                        &p.epoch,
                        &space,
                        &tid,
                        id,
                        &format!("launch-{}", self.id),
                    )
                    .await?;
                let sid = reply.session_id.as_deref().ok_or(api::Problem::Uncertain)?;
                let reference = reply
                    .session_ref
                    .as_deref()
                    .ok_or(api::Problem::Uncertain)?;
                self.session = Some(sid.to_owned());
                self.finish().await?;
                let view = api.snapshot(host).await?;
                self.verify(&view)?;
                if !view.sessions.iter().any(|s| {
                    s.session_id == sid
                        && s.session_ref == reference
                        && s.owned
                        && s.alive
                        && s.space_id == space
                        && s.tab_id == tid
                }) {
                    return Err(Problem::Changed);
                }
                if let Some(name) = &r.name {
                    self.begin("name new agent").await?;
                    ws.name_launch(host, sid, name).await?;
                    let view = api.snapshot(host).await?;
                    self.verify(&view)?;
                    if !view.sessions.iter().any(|s| {
                        s.session_id == sid
                            && s.session_ref == reference
                            && s.owned
                            && s.name == *name
                            && s.space_id == space
                            && s.tab_id == tid
                    }) {
                        return Err(Problem::Changed);
                    }
                    self.finish().await?;
                }
                if let Some(text) = task {
                    if !await_ready(api, &p.epoch, &space, &tid, &reply).await {
                        return Ok(self.result(
                            "partial",
                            "Agent launched. It wasn't ready, so I didn't send the task.",
                        ));
                    }
                    self.begin("submit task").await?;
                    api.message(
                        host,
                        &p.epoch,
                        sid,
                        reference,
                        text,
                        &format!("message-{}", self.id),
                    )
                    .await?;
                    self.finish().await?;
                    return Ok(self.result(
                        "submitted",
                        "Agent launched and task submitted. Completion is unverified.",
                    ));
                }
                Ok(self.result("launched", "Agent launched."))
            }
        }
    }
}

pub async fn execute(
    db: &SqlitePool,
    ws: &Workspace,
    api: &Client,
    owner: &str,
    plan: &Plan,
    id: &str,
) -> Result<Value, Problem> {
    let _lock = ws.lock.lock().await;
    if let Some(value) = lookup(db, owner, id).await? {
        return Ok(value);
    }
    if prepare(ws, api, plan.request.clone())
        .await
        .map_err(|_| Problem::Changed)?
        != *plan
    {
        return Err(Problem::Changed);
    }
    let mut progress = Progress {
        db,
        id,
        plan,
        space: plan.space.id.clone(),
        tab: plan.tab.as_ref().and_then(|t| t.id.clone()),
        session: None,
        done: vec![],
        pending: None,
    };
    let first = progress.result("uncertain", "Check the workspace before retrying.");
    let inserted=sqlx::query("INSERT INTO workspace_receipts(action_id,owner,result) VALUES(?,?,?) ON CONFLICT DO NOTHING")
        .bind(id).bind(owner).bind(first.to_string()).execute(db).await?;
    if inserted.rows_affected() != 1 {
        return Err(Problem::Storage);
    }
    let result = match progress.run(ws, api).await {
        Ok(receipt) => receipt,
        Err(Problem::Storage) => return Err(Problem::Storage),
        Err(e) => {
            let state = if progress.pending.is_some()
                && matches!(
                    e,
                    Problem::Remote(api::Problem::Uncertain | api::Problem::Conflict)
                        | Problem::Changed
                ) {
                "uncertain"
            } else if !progress.done.is_empty() {
                "partial"
            } else {
                "failed"
            };
            let text = match state {
                "uncertain" => "A Side2 step is unverified. Check before retrying.",
                "partial" if progress.session.is_some() && progress.tab.is_none() => {
                    "Agent started without a confirmed tab. Check Side2."
                }
                "partial" => "Some steps completed. Check Side2 before retrying.",
                _ => e.message(),
            };
            progress.result(state, text)
        }
    };
    progress.save(&result).await?;
    Ok(result)
}
