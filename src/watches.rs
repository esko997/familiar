//! One-shot agent watches. SQLite stores the selected identity, display
//! labels and one possible notification per watch. Never persist event data,
//! credentials, terminal contents or a success verdict inferred from idleness.
use crate::observer::{Agent, Identity, Observer, Snapshot};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
    time::{MissedTickBehavior, interval},
};
use uuid::Uuid;

const IDLE_DELAY: Duration = Duration::from_secs(6);
const MAX_GAP: Duration = Duration::from_secs(18);
const ACTIVE_SECONDS: i64 = 7 * 86400;
const RETAIN_SECONDS: i64 = 30 * 86400;

pub struct Watches {
    db: SqlitePool,
    live: watch::Receiver<Option<Snapshot>>,
    // Serialize registering against a new view with processing an older
    // observation, so a late sample cannot fire a newly created watch.
    gate: Arc<Mutex<()>>,
    worker: JoinHandle<()>,
}

impl Drop for Watches {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Watches {
    pub async fn open(db: &SqlitePool, observer: &Observer) -> Result<Self> {
        Self::start(db, observer.subscribe()).await
    }

    async fn start(db: &SqlitePool, live: watch::Receiver<Option<Snapshot>>) -> Result<Self> {
        sqlx::raw_sql(
            "CREATE TABLE IF NOT EXISTS agent_watches (
                watch_id TEXT PRIMARY KEY NOT NULL,
                owner TEXT NOT NULL,
                peer TEXT NOT NULL,
                daemon_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                project TEXT NOT NULL,
                tab TEXT NOT NULL,
                task TEXT NOT NULL,
                created INTEGER NOT NULL DEFAULT (unixepoch()),
                finished INTEGER,
                outcome TEXT CHECK (outcome IN ('idle','exited','blocked','interrupted','expired'))
            );
            CREATE UNIQUE INDEX IF NOT EXISTS active_watch
            ON agent_watches(owner,peer,daemon_id,session_id) WHERE outcome IS NULL;",
        )
        .execute(db)
        .await?;
        // Preserve previously registered watches when upgrading from 0.14.
        if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pragma_table_info('agent_watches') WHERE name='round_end')").fetch_one(db).await?{
            sqlx::query("ALTER TABLE agent_watches ADD COLUMN round_end TEXT").execute(db).await?;
        }
        expire(db).await?;
        let gate = Arc::new(Mutex::new(()));
        let worker = tokio::spawn(monitor(db.clone(), live.clone(), gate.clone()));
        Ok(Self {
            db: db.clone(),
            live,
            gate,
            worker,
        })
    }

    /// Register one watch on the exact current agent. Always recheck the
    /// observer before accepting a previously resolved label.
    pub async fn watch(&self, owner: &str, agent: &Agent) -> Result<String> {
        let _lock = self.gate.lock().await;
        let snapshot = self.live.borrow().clone().filter(Snapshot::fresh);
        let view = snapshot.ok_or_else(|| anyhow::anyhow!("Side2 is unavailable"))?;
        self.register(owner, agent, &view.agents).await
    }

    pub async fn watch_many(&self, owner: &str, agents: &[Agent]) -> Result<Vec<String>> {
        let _lock = self.gate.lock().await;
        let latest = self
            .live
            .borrow()
            .clone()
            .filter(Snapshot::fresh)
            .ok_or_else(|| anyhow::anyhow!("Side2 is unavailable"))?;
        self.insert_all(owner, agents, &latest.agents).await
    }
    async fn register(&self, owner: &str, agent: &Agent, latest: &[Agent]) -> Result<String> {
        Ok(self
            .insert_all(owner, std::slice::from_ref(agent), latest)
            .await?
            .remove(0))
    }
    async fn insert_all(
        &self,
        owner: &str,
        agents: &[Agent],
        latest: &[Agent],
    ) -> Result<Vec<String>> {
        ensure!((1..=5).contains(&agents.len()), "invalid watch count");
        let mut tx = self.db.begin().await?;
        let mut ids = vec![];
        for agent in agents {
            ensure!(
                agent.state == "working" && agent.round_end.is_none() && latest.contains(agent),
                "Agent is no longer working"
            );
            let id = &agent.identity;
            // The first write locks out competing registrations until the lookup
            // completes. Even a full registry can return an existing watch ID.
            sqlx::query(
            "INSERT INTO agent_watches(watch_id,owner,peer,daemon_id,session_id,project,tab,task)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8
             WHERE (SELECT count(*) FROM agent_watches WHERE owner=?2)<24
             AND (SELECT count(*) FROM agent_watches)<256
             ON CONFLICT(owner,peer,daemon_id,session_id) WHERE outcome IS NULL DO NOTHING",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(owner)
        .bind(&id.peer)
        .bind(&id.daemon_id)
        .bind(&id.session_id)
        .bind(&agent.project)
        .bind(&agent.tab)
        .bind(&agent.task)
        .execute(&mut *tx)
        .await?;
            let key = sqlx::query_scalar(
                "SELECT watch_id FROM agent_watches WHERE owner=? AND peer=? AND daemon_id=?
             AND session_id=? AND outcome IS NULL",
            )
            .bind(owner)
            .bind(&id.peer)
            .bind(&id.daemon_id)
            .bind(&id.session_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Watch limit reached"))?;
            ensure!(!ids.contains(&key), "duplicate watch");
            ids.push(key);
        }
        tx.commit().await?;
        Ok(ids)
    }

    /// Pending notifications come first. Peeking never acknowledges any
    /// item. The only identifier returned to a device is its watch UUID.
    pub async fn list(&self, owner: &str) -> Result<Value> {
        let rows = sqlx::query(
            "SELECT watch_id,peer,project,tab,task,created,finished,COALESCE(round_end,outcome) AS outcome
             FROM agent_watches WHERE owner=?
             ORDER BY outcome IS NULL, finished, created, rowid",
        )
        .bind(owner)
        .fetch_all(&self.db)
        .await?;
        let mut pending = 0;
        let mut items = vec![];
        for row in rows {
            let host: &str = row.try_get("peer")?;
            let task: &str = row.try_get("task")?;
            let outcome: Option<&str> = row.try_get("outcome")?;
            let text = match outcome {
                Some("completed") => format!("{task} on {host} reported completion."),
                Some("failed") => format!("{task} on {host} reported failure."),
                Some("cancelled") => format!("{task} on {host} reported cancellation."),
                Some("ended") => {
                    format!("The round for {task} on {host} ended without a reported outcome.")
                }
                Some("idle") => format!(
                    "{task} on {host} became idle. I can't verify whether the work succeeded."
                ),
                Some("blocked") => format!("{task} on {host} needs your input."),
                Some("exited") => format!("{task} on {host} exited."),
                Some("expired") => {
                    format!("The watch for {task} on {host} expired after seven days.")
                }
                Some(_) => format!("I lost track of the original round for {task} on {host}."),
                None => format!("Watching {task} on {host}."),
            };
            let state = if outcome.is_some() {
                pending += 1;
                "pending"
            } else {
                "watching"
            };
            items.push(json!({
                "watch_id":row.try_get::<&str,_>("watch_id")?, "host":host,"task":task,
                "project":row.try_get::<&str,_>("project")?, "tab":row.try_get::<&str,_>("tab")?,
                "created_at":row.try_get::<i64,_>("created")?, "finished_at":row.try_get::<Option<i64>,_>("finished")?,
                "state":state,"outcome":outcome,"text":text
            }));
        }
        if owner=="owner" && let Some((id,text,at))=sqlx::query_as::<_,(String,String,i64)>("SELECT id,body,created FROM daily_briefings WHERE acknowledged=0 AND created>unixepoch()-86400 ORDER BY day DESC LIMIT 1").fetch_optional(&self.db).await?{
            items.insert(pending,json!({"watch_id":id,"state":"pending","outcome":"briefing","host":"","project":"","tab":"","task":"Morning briefing","created_at":at,"finished_at":at,"text":text}));
            pending+=1;
        }
        let text = match items.len() {
            0 => json!("No agent watches."),
            n if pending == 0 && n > 1 => json!(format!("Watching {n} agents.")),
            _ => items[0]["text"].clone(),
        };
        Ok(json!({"pending":pending,"text":text,"watches":items}))
    }

    pub async fn pending(&self, owner: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_watches WHERE owner=?1 AND outcome IS NOT NULL)
            OR (?1='owner' AND EXISTS(SELECT 1 FROM daily_briefings WHERE acknowledged=0 AND created>unixepoch()-86400))",
        )
        .bind(owner)
        .fetch_one(&self.db)
        .await?)
    }
    pub async fn ack(&self, owner: &str, id: &str) -> Result<bool> {
        if owner == "owner"
            && sqlx::query(
                "UPDATE daily_briefings SET acknowledged=1 WHERE id=? AND acknowledged=0",
            )
            .bind(id)
            .execute(&self.db)
            .await?
            .rows_affected()
                == 1
        {
            return Ok(true);
        }
        self.remove(owner, id, true).await
    }
    pub async fn cancel(&self, owner: &str, id: &str) -> Result<bool> {
        self.remove(owner, id, false).await
    }

    async fn remove(&self, owner: &str, id: &str, pending: bool) -> Result<bool> {
        if Uuid::parse_str(id).is_err() {
            return Ok(false);
        }
        Ok(sqlx::query(
            "DELETE FROM agent_watches WHERE owner=? AND watch_id=? AND (outcome IS NOT NULL)=?",
        )
        .bind(owner)
        .bind(id)
        .bind(pending)
        .execute(&self.db)
        .await?
        .rows_affected()
            == 1)
    }
}

async fn expire(db: &SqlitePool) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "UPDATE agent_watches SET outcome='expired',finished=created+?1
        WHERE outcome IS NULL AND created+?1<=unixepoch()",
    )
    .bind(ACTIVE_SECONDS)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM agent_watches WHERE finished<=unixepoch()-?")
        .bind(RETAIN_SECONDS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Default)]
struct Tracker {
    // Deliberately ephemeral. Never count time disconnected or asleep
    // towards an idle observation, including a Familiar restart.
    idle_since: HashMap<String, Instant>,
    last: Option<Instant>,
}

impl Tracker {
    async fn observe(&mut self, db: &SqlitePool, agents: &[Agent], at: Instant) -> Result<()> {
        if self
            .last
            .is_some_and(|last| at.saturating_duration_since(last) >= MAX_GAP)
        {
            self.idle_since.clear();
        }
        self.last = Some(at);
        let watching = sqlx::query(
            "SELECT watch_id,peer,daemon_id,session_id FROM agent_watches WHERE outcome IS NULL",
        )
        .fetch_all(db)
        .await?;
        let mut idle = HashMap::new();
        for row in watching {
            let watch: &str = row.try_get("watch_id")?;
            let target = Identity {
                peer: row.try_get("peer")?,
                daemon_id: row.try_get("daemon_id")?,
                session_id: row.try_get("session_id")?,
            };
            let agent = agents.iter().find(|a| a.identity == target);
            let round_end = agent.and_then(|a| a.round_end.as_deref());
            let outcome = match agent.map(|a| a.state.as_str()) {
                _ if round_end.is_some() => "idle",
                Some("blocked") => "blocked",
                Some("exited") => "exited",
                Some("idle") => {
                    let since = self.idle_since.get(watch).copied().unwrap_or(at);
                    if at.saturating_duration_since(since) < IDLE_DELAY {
                        idle.insert(watch.to_owned(), since);
                        continue;
                    }
                    "idle"
                }
                None if agents.iter().any(|a| {
                    a.identity.peer == target.peer
                        && (a.identity.daemon_id != target.daemon_id
                            || a.identity.session_id.split('/').next()
                                == target.session_id.split('/').next())
                }) =>
                {
                    "interrupted"
                }
                // Absent, unknown and still-working sessions remain armed.
                _ => continue,
            };
            sqlx::query(
                "UPDATE agent_watches SET outcome=?,round_end=?,finished=unixepoch()
                WHERE watch_id=? AND outcome IS NULL AND created+?>unixepoch()",
            )
            .bind(outcome)
            .bind(round_end)
            .bind(watch)
            .bind(ACTIVE_SECONDS)
            .execute(db)
            .await?;
        }
        self.idle_since = idle;
        Ok(())
    }
}

async fn monitor(
    db: SqlitePool,
    mut live: watch::Receiver<Option<Snapshot>>,
    gate: Arc<Mutex<()>>,
) {
    let mut tracker = Tracker::default();
    let mut cleanup = interval(Duration::from_secs(60));
    cleanup.set_missed_tick_behavior(MissedTickBehavior::Skip);
    cleanup.tick().await;
    live.mark_changed();
    loop {
        tokio::select! {
            _ = cleanup.tick() => {
                if expire(&db).await.is_err() {
                    eprintln!("Watch retention check failed");
                }
            }
            changed = live.changed() => {
                if changed.is_err() {
                    break;
                }
                let _lock = gate.lock().await;
                let sample = live.borrow_and_update().clone().filter(Snapshot::fresh);
                let Some(sample) = sample else {
                    tracker = Tracker::default();
                    continue;
                };
                if tracker.observe(&db, &sample.agents, Instant::now()).await.is_err() {
                    tracker = Tracker::default();
                    eprintln!("Watch storage unavailable");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
