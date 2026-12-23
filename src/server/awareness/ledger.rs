//! No SQL transaction spans a network request. Each read rechecks the host
//! allowlist and retention window, including after configuration changes.
use super::*;
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use sqlx::Row;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Quiet,
    CatchUp,
    Notify,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
            Self::CatchUp => "catch_up",
            Self::Notify => "notify",
        }
    }
}

pub(super) async fn prune(db: &SqlitePool) -> sqlx::Result<()> {
    sqlx::raw_sql(
        "DELETE FROM work_focus WHERE created<=unixepoch()-1200;
         DELETE FROM work_updates WHERE kind='progress' AND seen<=unixepoch()-2592000;
         DELETE FROM work_notices WHERE created<=unixepoch()-86400;
         DELETE FROM work_threads WHERE observed<=unixepoch()-2592000 AND
             NOT EXISTS (SELECT 1 FROM work_updates u WHERE u.thread=work_threads.thread);",
    )
    .execute(db)
    .await?;
    Ok(())
}

fn state(a: &Agent) -> &str {
    a.round_end.as_deref().unwrap_or(&a.state)
}

pub(super) async fn observe(db: &SqlitePool, agents: &[&Agent]) -> Result<()> {
    // Only announce observed transitions. Starting a worker, seeing an old
    // waiting agent or reconnecting after a gap must never flood the inbox.
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    for a in agents {
        let key = thread(a);
        let r = round(a);
        let state = state(a);
        let old = sqlx::query_as::<_, (String, String, String, i64)>(
            "SELECT round,state,initiative,unixepoch()-observed FROM work_threads WHERE thread=?",
        )
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;
        let changed = old
            .as_ref()
            .is_none_or(|(last, before, _, _)| last != &r || before != state);
        if !changed
            && old
                .as_ref()
                .is_some_and(|(_, _, _, age)| (0..9).contains(age))
        {
            continue;
        }
        sqlx::query(
            "INSERT INTO work_threads(thread,peer,project,tab,label,round,state)
            VALUES(?,?,?,?,?,?,?)
            ON CONFLICT(thread) DO UPDATE SET
              project=excluded.project,tab=excluded.tab,label=excluded.label,
              observed=unixepoch(),changed=CASE WHEN ? THEN unixepoch() ELSE changed END,
              report=CASE WHEN round=excluded.round THEN report END,
              checked=CASE WHEN NOT ? THEN checked END,round=excluded.round,state=excluded.state",
        )
        .bind(&key)
        .bind(&a.host)
        .bind(&a.project)
        .bind(&a.tab)
        .bind(&a.task)
        .bind(&r)
        .bind(state)
        .bind(changed)
        .bind(changed)
        .execute(&mut *tx)
        .await?;
        if !changed {
            continue;
        }
        sqlx::query("DELETE FROM work_notices WHERE thread=?")
            .bind(&key)
            .execute(&mut *tx)
            .await?;
        let Some((_, before, mode, age)) = old else {
            continue;
        };
        if mode == "quiet"
            || !(0..=24).contains(&age)
            || !matches!(before.as_str(), "working" | "blocked")
            || !matches!(
                state,
                "idle" | "completed" | "failed" | "ended" | "cancelled" | "blocked" | "exited"
            )
        {
            continue;
        }
        sqlx::query("INSERT INTO work_notices(id,thread,state) VALUES(?,?,?)")
            .bind(Uuid::new_v4().to_string())
            .bind(&key)
            .bind(state)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn ready(
    db: &SqlitePool,
    cfg: &Workspace,
) -> Result<Vec<(String, Option<String>)>> {
    Ok(sqlx::query_as(
        "SELECT thread,CASE WHEN retry=0 THEN report END FROM work_threads
        WHERE peer IN (SELECT value FROM json_each(?)) AND observed>unixepoch()-24
        AND state NOT IN ('exited','unknown')
        AND (checked IS NULL OR checked<=unixepoch()-CASE WHEN retry=1 THEN 90 WHEN state='working' THEN 45 ELSE 600 END)
        ORDER BY checked IS NOT NULL, checked, state!='working', rowid",
    )
    .bind(cfg.allowed())
    .fetch_all(db)
    .await?)
}

pub(super) async fn checked(db: &SqlitePool, a: &Agent) -> Result<()> {
    sqlx::query(
        "UPDATE work_threads SET checked=unixepoch() WHERE thread=? AND round=? AND state=?",
    )
    .bind(thread(a))
    .bind(round(a))
    .bind(state(a))
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn record(
    db: &SqlitePool,
    a: &Agent,
    source: &str,
    d: digest::Digest,
) -> Result<()> {
    let key = thread(a);
    let r = round(a);
    let mut tx = db.begin().await?;
    // Drop a late inference if the same session advanced while we waited.
    // Retry degraded selections without losing any strong explicit evidence.
    let ok = sqlx::query(
        "UPDATE work_threads SET report=?,retry=? WHERE thread=? AND round=? AND state=?
                        AND (report IS NOT ? OR retry=1)",
    )
    .bind(source)
    .bind(d.degraded)
    .bind(&key)
    .bind(&r)
    .bind(state(a))
    .bind(source)
    .execute(&mut *tx)
    .await?;
    if ok.rows_affected() == 0 {
        return Ok(());
    }
    use digest::Fact;
    let items =
        d.progress
            .into_iter()
            .map(|line| ("progress", line))
            .chain(d.facts.into_iter().map(|f| match f {
                Fact::Decision(line) => ("decision", line),
                Fact::Open(line) => ("open", line),
                Fact::Resolved(line) => ("resolved", line),
                Fact::Withdrawn(line) => ("withdrawn", line),
            }));
    for (kind, line) in items {
        let topic = digest::topic(&line);
        let suppressed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_forgotten WHERE thread=? AND fingerprint=?)",
        )
        .bind(&key)
        .bind(hash(json!([key, kind, line])))
        .fetch_one(&mut *tx)
        .await?;
        if matches!(kind, "resolved" | "withdrawn")
            || (kind == "decision"
                && line
                    .to_lowercase()
                    .starts_with("we changed our decision to "))
        {
            // Never assume an arbitrary one of several blockers was the
            // resolved one. Also allow an explicit, unambiguous correction.
            let replaces = if kind == "resolved" {
                "open"
            } else {
                "decision"
            };
            sqlx::query(
                "DELETE FROM work_updates WHERE thread=?1 AND kind=?3 AND
                ((?2 IS NOT NULL AND topic=?2) OR (?2 IS NULL AND topic IS NULL AND
                    (SELECT count(*) FROM work_updates WHERE thread=?1 AND kind=?3)=1))",
            )
            .bind(&key)
            .bind(&topic)
            .bind(replaces)
            .execute(&mut *tx)
            .await?;
            if matches!(kind, "resolved" | "withdrawn") {
                continue;
            }
        }
        if kind != "progress" && topic.is_some() {
            sqlx::query(
                "DELETE FROM work_updates WHERE thread=? AND kind=? AND topic=? AND body!=?",
            )
            .bind(&key)
            .bind(kind)
            .bind(&topic)
            .bind(&line)
            .execute(&mut *tx)
            .await?;
        }
        // A forgotten correction still supersedes the obsolete choice in
        // an overlapping transcript. Never reinsert the correction itself.
        if suppressed {
            continue;
        }
        sqlx::query("INSERT OR IGNORE INTO work_updates(id,thread,round,report,kind,body,topic,project,tab,label)
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10 WHERE ?5='progress' OR
            NOT EXISTS(SELECT 1 FROM work_updates WHERE thread=?2 AND kind=?5 AND body=?6)")
            .bind(Uuid::new_v4().to_string()).bind(&key).bind(&r).bind(source)
            .bind(kind).bind(line).bind(topic).bind(&a.project).bind(&a.tab).bind(&a.task)
            .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn change(db: &SqlitePool, cfg: &Workspace, key: &str, mode: Mode) -> Result<()> {
    let mut tx = db.begin().await?;
    let r = sqlx::query(
        "UPDATE work_threads SET initiative=? WHERE thread=?
        AND peer IN (SELECT value FROM json_each(?)) AND observed>unixepoch()-24",
    )
    .bind(mode.key())
    .bind(key)
    .bind(cfg.allowed())
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() != 1 {
        return Err(Failure::NotFound);
    }
    sqlx::query("DELETE FROM work_notices WHERE thread=?")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct Setting {
    mode: Mode,
}

pub(in crate::server) async fn set_mode(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
    Json(setting): Json<Setting>,
) -> Result<Json<Value>> {
    let cfg = app.workspace(&client).ok_or(Failure::Forbidden)?;
    if !app
        .sessions()
        .is_some_and(|s| s.agents.iter().any(|a| thread(a) == id))
    {
        return Err(Failure::NotFound);
    }
    change(app.work_db(), cfg, &id, setting.mode).await?;
    Ok(Json(json!({"mode":setting.mode.key()})))
}

pub(in crate::server) async fn forget(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let cfg = app.workspace(&client).ok_or(Failure::Forbidden)?;
    remove(app.work_db(), cfg, &id).await?;
    Ok(Json(json!({"forgotten":true})))
}

async fn remove(db: &SqlitePool, cfg: &Workspace, id: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    let Some((key, kind, line)) = sqlx::query_as::<_, (String, String, String)>(
        "DELETE FROM work_updates WHERE id=? AND thread IN
        (SELECT thread FROM work_threads WHERE peer IN (SELECT value FROM json_each(?)))
        RETURNING thread,kind,body",
    )
    .bind(id)
    .bind(cfg.allowed())
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Err(Failure::NotFound);
    };
    let stamp = hash(json!([key, kind, line]));
    sqlx::query("INSERT OR IGNORE INTO work_forgotten(thread,fingerprint) VALUES(?,?)")
        .bind(&key)
        .bind(stamp)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM work_updates WHERE thread=? AND kind=? AND body=?")
        .bind(key)
        .bind(kind)
        .bind(line)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

// A direct prompt check can see a new round before the observer poll.
pub(super) async fn recent_reports(
    db: &SqlitePool,
    cfg: &Workspace,
) -> Result<std::collections::HashMap<String, i64>> {
    let rows = sqlx::query_as::<_, (String, i64)>(
        "SELECT t.round, MAX(u.seen) FROM work_threads t JOIN work_updates u
        ON t.thread=u.thread AND t.round=u.round AND t.report=u.report
        WHERE t.peer IN (SELECT value FROM json_each(?)) AND t.state='working'
          AND u.kind='progress' AND u.seen BETWEEN unixepoch()-900 AND unixepoch()
        GROUP BY t.round",
    )
    .bind(cfg.allowed())
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().collect())
}

// An on-demand read must honor tombstones from the private digest too.
pub(super) async fn forgotten(db: &SqlitePool, key: &str, line: &str) -> Result<bool> {
    let fingerprints = ["progress", "decision", "open"].map(|kind| hash(json!([key, kind, line])));
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM work_forgotten WHERE thread=? AND fingerprint IN (SELECT value FROM json_each(?)))")
       .bind(key).bind(json!(fingerprints).to_string()).fetch_one(db).await?)
}

pub(super) async fn current(db: &SqlitePool, a: &Agent) -> Result<Option<(i64, String)>> {
    Ok(sqlx::query_as(
        "SELECT u.seen,u.body FROM work_updates u JOIN work_threads t
        ON t.thread=u.thread AND t.round=u.round AND t.report=u.report
        WHERE u.thread=? AND u.round=? AND u.kind='progress' AND u.seen>unixepoch()-2592000",
    )
    .bind(thread(a))
    .bind(round(a))
    .fetch_optional(db)
    .await?)
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(in crate::server) struct Page {
    before: Option<String>,
}

pub(super) struct Filter<'a> {
    pub key: Option<&'a str>,
    pub kind: &'a str,
    pub target: &'a str,
}

// The inspection page is bounded. A spoken query searches past that page,
// and stops as soon as it has enough relevant evidence for one short turn.
async fn query(
    db: &SqlitePool,
    cfg: &Workspace,
    filter: Option<Filter<'_>>,
    page: Page,
) -> Result<(Vec<Value>, Option<String>)> {
    use futures_util::TryStreamExt;
    let parse = |s: &str| {
        let (time, id) = s.split_once('.')?;
        Some((time.parse::<i64>().ok()?, id.parse::<i64>().ok()?))
    };
    let (time, id) = match page.before.as_deref() {
        None => (i64::MAX, i64::MAX),
        Some(s) => parse(s).ok_or(Failure::BadInput)?,
    };
    let kind = filter.as_ref().map(|q| q.kind);
    let limit = if filter.is_some() { 3 } else { 256 };
    let mut data = sqlx::query(
        "SELECT u.id,u.rowid AS position,u.thread,t.peer,u.label,u.project,u.tab,u.kind,u.body,u.seen,
        (t.round=u.round AND t.report=u.report) AS latest
        FROM work_updates u JOIN work_threads t ON t.thread=u.thread
        WHERE (?1 IS NULL OR t.thread=?1) AND t.peer IN (SELECT value FROM json_each(?2))
        AND (?3 IS NULL OR u.kind=?3) AND (u.seen,u.rowid)<(?4,?5)
        AND (kind!='progress' OR seen>unixepoch()-2592000)
        ORDER BY u.seen DESC,u.rowid DESC",
    )
    .bind(filter.as_ref().and_then(|q|q.key))
    .bind(cfg.allowed())
    .bind(kind)
    .bind(time)
    .bind(id)
    .fetch(db);
    let mut out = Vec::new();
    let mut cursor = None;
    while let Some(row) = data.try_next().await? {
        let field = |k: &str| row.get::<&str, _>(k);
        if let Some(q) = &filter
            && !q.target.is_empty()
            && !intent::matches(
                q.target,
                field("label"),
                field("project"),
                field("tab"),
                field("peer"),
            )
        {
            continue;
        }
        if out.len() == limit {
            return Ok((out, cursor));
        }
        let seen = row.get::<i64, _>("seen");
        cursor = Some(format!("{seen}.{}", row.get::<i64, _>("position")));
        out.push(json!({"id":field("id"),"thread":field("thread"),
            "host":field("peer"),"name":field("label"),"tab":field("tab"),"project":field("project"),
            "kind":field("kind"),"text":field("body"),"observed_at":seen,
            "latest":row.get::<bool,_>("latest")}));
        if filter.is_some() && (out.len() == limit || kind == Some("progress")) {
            break;
        }
    }
    Ok((out, None))
}

pub(super) struct SearchFilter<'a> {
    pub key: Option<&'a str>,
    pub kind: &'a str,
    pub target: &'a str,
    pub query: Option<&'a str>,
    pub scoped: bool,
}

pub(super) struct HistoryPage {
    pub rows: Vec<Value>,
    pub total: usize,
    pub truncated: bool,
}

fn query_tokens(raw: &str) -> Vec<String> {
    let words = intent::words(raw);
    let all: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
    if all.len() <= 1 {
        return all;
    }
    let mut out = Vec::new();
    for w in all.into_iter().take(8) {
        if w.len() >= 2 && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

fn matches_query(tokens: &[String], fields: &[&str]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let haystack = fields
        .iter()
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    tokens.iter().all(|tok| haystack.contains(tok))
}

async fn search_layer(
    db: &SqlitePool,
    cfg: &Workspace,
    filter: &SearchFilter<'_>,
    kind: Option<&str>,
    tokens: &[String],
    limit: usize,
) -> Result<HistoryPage> {
    use futures_util::TryStreamExt;
    let mut data = sqlx::query(
        "SELECT u.id,u.rowid AS position,u.thread,t.peer,u.label,u.project,u.tab,u.kind,u.body,u.topic,u.seen,
        (t.round=u.round AND t.report=u.report) AS latest
        FROM work_updates u JOIN work_threads t ON t.thread=u.thread
        WHERE (?1 IS NULL OR t.thread=?1) AND t.peer IN (SELECT value FROM json_each(?2))
        AND (?3 IS NULL OR u.kind=?3)
        AND (u.kind!='progress' OR u.seen>unixepoch()-2592000)
        ORDER BY u.seen DESC,u.rowid DESC",
    )
    .bind(filter.key)
    .bind(cfg.allowed())
    .bind(kind)
    .fetch(db);
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    while let Some(row) = data.try_next().await? {
        let field = |k: &str| row.get::<&str, _>(k);
        if !filter.target.is_empty()
            && !intent::matches(
                filter.target,
                field("label"),
                field("project"),
                field("tab"),
                field("peer"),
            )
        {
            continue;
        }
        let topic: Option<&str> = row.get("topic");
        if !matches_query(
            tokens,
            &[
                field("body"),
                topic.unwrap_or(""),
                field("label"),
                field("project"),
                field("tab"),
            ],
        ) {
            continue;
        }
        total += 1;
        if rows.len() < limit {
            rows.push(json!({
                "id": field("id"),
                "thread": field("thread"),
                "host": field("peer"),
                "name": field("label"),
                "tab": field("tab"),
                "project": field("project"),
                "kind": field("kind"),
                "text": field("body"),
                "observed_at": row.get::<i64, _>("seen"),
                "latest": row.get::<bool, _>("latest")
            }));
        } else {
            truncated = true;
            if total >= 64 {
                break;
            }
        }
    }
    Ok(HistoryPage {
        rows,
        total,
        truncated,
    })
}

pub(super) async fn search_history(
    db: &SqlitePool,
    cfg: &Workspace,
    filter: SearchFilter<'_>,
) -> Result<HistoryPage> {
    let tokens = filter.query.map(query_tokens).unwrap_or_default();
    if filter.kind != "history" {
        let limit = if filter.scoped {
            if filter.kind == "progress" { 3 } else { 6 }
        } else {
            12
        };
        return search_layer(db, cfg, &filter, Some(filter.kind), &tokens, limit).await;
    }
    if !tokens.is_empty() {
        let limit = if filter.scoped { 8 } else { 12 };
        return search_layer(db, cfg, &filter, None, &tokens, limit).await;
    }
    let per_layer = if filter.scoped { 2 } else { 4 };
    let mut rows = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    for kind in ["progress", "decision", "open"] {
        let page = search_layer(db, cfg, &filter, Some(kind), &tokens, per_layer).await?;
        rows.extend(page.rows);
        total += page.total;
        truncated |= page.truncated;
    }
    Ok(HistoryPage {
        rows,
        total,
        truncated,
    })
}

pub(super) async fn saved_counts(
    db: &SqlitePool,
    cfg: &Workspace,
) -> Result<std::collections::HashMap<String, (usize, usize)>> {
    let rows = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT u.thread, u.kind, COUNT(*) FROM work_updates u
        JOIN work_threads t ON t.thread=u.thread
        WHERE t.peer IN (SELECT value FROM json_each(?))
        AND u.kind IN ('decision', 'open')
        GROUP BY u.thread, u.kind",
    )
    .bind(cfg.allowed())
    .fetch_all(db)
    .await?;
    let mut map: std::collections::HashMap<String, (usize, usize)> =
        std::collections::HashMap::new();
    for (thread_id, kind, count) in rows {
        let entry = map.entry(thread_id).or_default();
        let n = usize::try_from(count).unwrap_or(0);
        if kind == "decision" {
            entry.0 += n;
        } else if kind == "open" {
            entry.1 += n;
        }
    }
    Ok(map)
}

pub(super) async fn recall(
    db: &SqlitePool,
    cfg: &Workspace,
    filter: Filter<'_>,
) -> Result<Vec<Value>> {
    if filter.kind != "history" {
        return Ok(query(db, cfg, Some(filter), Page::default()).await?.0);
    }
    // One recent observation from each layer prevents busy progress feeds
    // from burying decisions and open issues in a three-sentence catch-up.
    let mut layers = Vec::new();
    for kind in ["progress", "decision", "open"] {
        let rows = query(db, cfg, Some(Filter { kind, ..filter }), Page::default())
            .await?
            .0;
        layers.extend(rows.into_iter().take(1));
    }
    Ok(layers)
}

pub(in crate::server) async fn inspect(
    State(app): State<Shared>,
    axum::extract::Query(page): axum::extract::Query<Page>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    let cfg = app.workspace(&client).ok_or(Failure::Forbidden)?;
    let rows = sqlx::query(
        "SELECT thread,peer,project,tab,label,observed,state,initiative,retry FROM work_threads
        WHERE peer IN (SELECT value FROM json_each(?)) ORDER BY observed DESC, rowid LIMIT 256",
    )
    .bind(cfg.allowed())
    .fetch_all(app.work_db())
    .await?;
    let threads=rows.iter().map(|r|json!({"id":r.get::<&str,_>("thread"),"host":r.get::<&str,_>("peer"),
        "project":r.get::<&str,_>("project"),"tab":r.get::<&str,_>("tab"),"name":r.get::<&str,_>("label"),
        "observed_at":r.get::<i64,_>("observed"),"retry":r.get::<bool,_>("retry"),"last_state":r.get::<&str,_>("state"),"mode":r.get::<&str,_>("initiative")})).collect::<Vec<_>>();
    let (updates, next) = query(app.work_db(), cfg, None, page).await?;
    let preferences = preferences::list(&app, cfg).await?;
    let notices = notices(&app, &client, "notify").await?;
    Ok(Json(
        json!({"pilot_until":cfg.pilot_until,"coverage":cfg.members(),"threads":threads,"updates":updates,"next":next,"preferences":preferences,"inbox":notices}),
    ))
}

pub(super) async fn missing_catch_up_hosts(app: &App, cfg: &Workspace) -> Result<Vec<String>> {
    let hosts = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT peer FROM work_threads WHERE initiative='catch_up'
        AND peer IN (SELECT value FROM json_each(?)) ORDER BY peer",
    )
    .bind(cfg.allowed())
    .fetch_all(app.work_db())
    .await?;
    let current = app.sessions();
    Ok(hosts
        .into_iter()
        .filter(|host| !current.as_ref().is_some_and(|s| s.hosts.contains(host)))
        .collect())
}

pub(in crate::server) async fn notices(
    app: &App,
    client: &Identity,
    mode: &str,
) -> Result<Vec<Value>> {
    let Some(cfg) = app.workspace(client) else {
        return Ok(vec![]);
    };
    let Some(snapshot) = app.sessions() else {
        return Ok(vec![]);
    };
    let data=sqlx::query("SELECT n.id,n.thread,n.state,t.label,t.peer,t.tab,t.project,n.created,t.round FROM work_notices n
        JOIN work_threads t ON n.thread=t.thread AND t.state=n.state
        WHERE t.initiative=? AND t.peer IN (SELECT value FROM json_each(?)) AND n.created>unixepoch()-86400
        ORDER BY n.created,n.rowid").bind(mode).bind(cfg.allowed()).fetch_all(app.work_db()).await?;
    let mut result = vec![];
    for row in data {
        let key: &str = row.get("thread");
        let event: &str = row.get("state");
        if !snapshot.agents.iter().any(|a| {
            thread(a) == key && round(a) == row.get::<&str, _>("round") && state(a) == event
        }) {
            continue;
        }
        let label: &str = row.get("label");
        let host: &str = row.get("peer");
        let action = match event {
            "blocked" => "needs your input",
            "idle" => "became idle",
            "completed" => "reported completion",
            "failed" => "reported a failure",
            "cancelled" => "reported a cancellation",
            "exited" => "exited",
            _ => "ended a round",
        };
        let at: i64 = row.get("created");
        result.push(json!({"watch_id":row.get::<&str,_>("id"),"thread":key,"round":row.get::<&str,_>("round"),"task":label,"host":host,
            "project":row.get::<&str,_>("project"),"tab":row.get::<&str,_>("tab"),"state":"pending",
            "outcome":event,"created_at":at,"finished_at":at,"text":format!("{label} on {host} {action}.")}));
    }
    Ok(result)
}

// This endpoint never touches ordinary watches. A companion with awareness
// can clear a personal notification without acquiring agent permissions.
pub(in crate::server) async fn dismiss(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    if !acknowledge(&app, &client, &id, "notify").await? {
        return Err(Failure::NotFound);
    }
    Ok(Json(json!({"acknowledged":true})))
}

pub(in crate::server) async fn acknowledge(
    app: &App,
    client: &Identity,
    id: &str,
    mode: &str,
) -> Result<bool> {
    let Some(cfg) = app.workspace(client) else {
        return Ok(false);
    };
    let r=sqlx::query("DELETE FROM work_notices WHERE id=? AND thread IN
        (SELECT thread FROM work_threads WHERE initiative=? AND peer IN (SELECT value FROM json_each(?)))")
        .bind(id).bind(mode).bind(cfg.allowed()).execute(app.work_db()).await?;
    Ok(r.rows_affected() == 1)
}

fn clip(s: &str, max: usize) -> &str {
    let s = s.trim();
    if s.len() <= max {
        s
    } else {
        &s[..s.floor_char_boundary(max)]
    }
}

#[derive(Default)]
struct ThreadMemory {
    summary: String,
    updated: i64,
    turns: std::collections::VecDeque<(i64, String, String)>,
}

pub(in crate::server) struct CompactionJob {
    pub thread_id: String,
    pub prior_summary: String,
    pub evicted: Vec<(String, String)>,
}

fn compact_fallback(prior: &str, evicted: &[(String, String)]) -> String {
    let mut parts = Vec::new();
    if !prior.trim().is_empty() {
        parts.push(prior.trim().to_owned());
    }
    for (u, a) in evicted {
        let u_short = clip(u, 120);
        let a_short = clip(a, 160);
        parts.push(format!("User asked: {u_short} -> Familiar answered: {a_short}"));
    }
    let joined = parts.join(" | ");
    const MAX_SUMMARY: usize = 1200;
    if joined.len() <= MAX_SUMMARY {
        joined
    } else {
        // Keep the newest end of the rolling summary.
        let start = joined.len() - MAX_SUMMARY;
        let boundary = (start..joined.len())
            .find(|&i| joined.is_char_boundary(i))
            .unwrap_or(joined.len());
        format!("...{}", joined[boundary..].trim_start())
    }
}

/// Bounded in-memory conversational working memory with rolling summary
/// compaction for the personal inquiry harness. Keeps recent chat + work
/// exchanges available to the local model without writing plaintext private
/// transcripts into SQLite.
#[derive(Default, Clone)]
pub(in crate::server) struct WorkingMemory(
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, ThreadMemory>>>,
);

impl WorkingMemory {
    pub(in crate::server) fn record(
        &self,
        thread_id: &str,
        user_text: &str,
        assistant_text: &str,
    ) -> Option<CompactionJob> {
        let user = clip(user_text, 2000);
        let assistant = clip(assistant_text, 2000);
        if user.is_empty() || assistant.is_empty() {
            return None;
        }
        let ts_now = now();
        let cutoff = ts_now - 86_400;
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, tm| {
            while tm.turns.front().is_some_and(|(ts, _, _)| *ts < cutoff) {
                tm.turns.pop_front();
            }
            !tm.turns.is_empty() || tm.updated >= cutoff
        });
        if !map.contains_key(thread_id) && map.len() >= 64 {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, tm)| tm.updated)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        let tm = map.entry(thread_id.to_owned()).or_default();
        tm.updated = ts_now;
        tm.turns
            .push_back((ts_now, user.to_owned(), assistant.to_owned()));

        let total_chars: usize = tm.turns.iter().map(|(_, u, a)| u.len() + a.len()).sum();
        let should_compact = tm.turns.len() > 12 || (tm.turns.len() > 6 && total_chars > 16_384);
        if should_compact {
            let pop_n = (tm.turns.len().saturating_sub(8)).clamp(1, 4);
            let mut evicted = Vec::with_capacity(pop_n);
            for _ in 0..pop_n {
                if let Some((_, u, a)) = tm.turns.pop_front() {
                    evicted.push((u, a));
                }
            }
            let prior = tm.summary.clone();
            tm.summary = compact_fallback(&prior, &evicted);
            return Some(CompactionJob {
                thread_id: thread_id.to_owned(),
                prior_summary: prior,
                evicted,
            });
        }
        None
    }

    pub(in crate::server) fn set_summary(&self, thread_id: &str, summary: String) {
        let clean = clip(summary.trim(), 1200);
        if clean.is_empty() {
            return;
        }
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tm) = map.get_mut(thread_id) {
            tm.summary = clean.to_owned();
        }
    }

    pub(in crate::server) fn load_with_summary(
        &self,
        thread_id: &str,
        limit: usize,
    ) -> (Option<String>, Vec<(String, String)>) {
        let cutoff = now() - 86_400;
        let map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tm) = map.get(thread_id) else {
            return (None, vec![]);
        };
        let valid: Vec<(String, String)> = tm
            .turns
            .iter()
            .filter(|(ts, _, _)| *ts >= cutoff)
            .map(|(_, u, a)| (u.clone(), a.clone()))
            .collect();
        let skip = valid.len().saturating_sub(limit);
        let summary = (!tm.summary.is_empty() && tm.updated >= cutoff).then(|| tm.summary.clone());
        (summary, valid.into_iter().skip(skip).collect())
    }
}

pub(in crate::server) fn spawn_compaction(app: &App, job: CompactionJob) {
    // Only spawn an async LLM compaction pass if the conversational model is configured.
    let client = app.upstream.client.clone();
    let url = format!(
        "{}/chat/completions",
        app.upstream.config.llm.trim_end_matches('/')
    );
    let model = app.upstream.config.model.clone();
    let mut prompt = String::from(
        "Condense the earlier conversation into 2 to 4 concise factual sentences preserving key topics, names, numbers, and decisions. Plain text only, no bullet lists.\n",
    );
    if !job.prior_summary.is_empty() {
        prompt.push_str("Previous summary: ");
        prompt.push_str(&job.prior_summary);
        prompt.push('\n');
    }
    prompt.push_str("Newly archived exchanges:\n");
    for (u, a) in &job.evicted {
        prompt.push_str("User: ");
        prompt.push_str(&clip(u, 400));
        prompt.push_str("\nFamiliar: ");
        prompt.push_str(&clip(a, 500));
        prompt.push('\n');
    }
    let body = json!({
        "model": model,
        "temperature": 0.1,
        "max_tokens": 220,
        "reasoning_effort": "none",
        "messages": [
            {"role": "system", "content": "You summarize earlier voice conversation turns into a brief, accurate rolling summary."},
            {"role": "user", "content": prompt}
        ]
    });
    let wm = app.working_memory.clone();
    let thread_id = job.thread_id;
    tokio::spawn(async move {
        let Ok(resp) = tokio::time::timeout(
            Duration::from_secs(12),
            client.post(&url).json(&body).send(),
        )
        .await
        else {
            return;
        };
        let Ok(resp) = resp else { return };
        if !resp.status().is_success() {
            return;
        }
        let Ok(val) = resp.json::<Value>().await else {
            return;
        };
        if let Some(raw) = val["choices"][0]["message"]["content"].as_str() {
            let cleaned = crate::spoken::clean(raw);
            if !cleaned.is_empty() && cleaned.len() <= 1200 {
                wm.set_summary(&thread_id, cleaned);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observer::Identity as Session;
    use digest::Fact::*;
    async fn setup() -> (SqlitePool, Workspace, Agent) {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../../schema.sql"))
            .execute(&db)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&db)
            .await
            .unwrap();
        let a = Agent {
            identity: Session {
                peer: "stage".into(),
                daemon_id: "22/80".into(),
                session_id: "1/80.3/7".into(),
            },
            host: "stage".into(),
            project: "Music".into(),
            tab: "Sound".into(),
            tab_id: "4".into(),
            task: "Mix".into(),
            state: "working".into(),
            harness: "codex".into(),
            round_end: None,
        };
        observe(&db, &[&a]).await.unwrap();
        let cfg = Workspace {
            hosts: vec!["stage".into()],
            learn_preferences: false,
            summarizer: None,
            ..Default::default()
        };
        (db, cfg, a)
    }
    #[tokio::test]
    async fn dated_recall_and_inspection_reach_older_projects() {
        let (db, cfg, a) = setup().await;
        record(
            &db,
            &a,
            "old",
            digest::Digest {
                progress: Some("I ran the first rehearsal.".into()),
                facts: vec![Decision("We chose the first take.".into())],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        sqlx::query("UPDATE work_updates SET seen=unixepoch()-70*86400")
            .execute(&db)
            .await
            .unwrap();
        // Hundreds of other decisions belong to a different project. The
        // source can reuse names, and observations can share the same second.
        sqlx::query("WITH RECURSIVE n(v) AS (VALUES(1) UNION ALL SELECT v+1 FROM n WHERE v<300)
            INSERT INTO work_updates(id,thread,kind,body,round,report,project,tab,label)
            SELECT 'id-'||v,?,'decision','Decision '||v,'r','rep'||v,'Other','Another','Misc' FROM n")
            .bind(thread(&a)).execute(&db).await.unwrap();
        let expected = recall(
            &db,
            &cfg,
            Filter {
                key: None,
                kind: "decision",
                target: "Music",
            },
        )
        .await
        .unwrap();
        assert_eq!(expected.len(), 1);
        assert_eq!(expected[0]["text"], "We chose the first take.");
        let (mut items, next) = query(&db, &cfg, None, Page::default()).await.unwrap();
        assert_eq!(items.len(), 256);
        assert!(next.is_some());
        let (second, end) = query(&db, &cfg, None, Page { before: next }).await.unwrap();
        assert!(end.is_none());
        items.extend(second);
        let ids = items
            .iter()
            .map(|u| u["id"].as_str().unwrap())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), 301);
        assert_eq!(items.len(), 301);
        assert!(items.contains(&expected[0]));
        assert!(matches!(
            query(
                &db,
                &cfg,
                None,
                Page {
                    before: Some("bad".into())
                }
            )
            .await,
            Err(Failure::BadInput)
        ));
        prune(&db).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM work_updates")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(count, 301);
    }

    #[tokio::test]
    async fn replace_only_matching_decisions_and_resolve_exact_open_issues() {
        let (db, cfg, a) = setup().await;
        let original = digest::Digest {
            facts: vec![
                Decision("Decision [voice]: Original.".into()),
                Decision("Decision [theme]: Dawn.".into()),
                Open("Open [map]: Find a route.".into()),
                Open("Open [take]: Check the clip.".into()),
            ],
            ..Default::default()
        };
        record(&db, &a, "first", original).await.unwrap();
        let replacement = digest::Digest {
            facts: vec![
                Decision("Decision [voice]: Quieter.".into()),
                Resolved("The blocker is resolved.".into()),
            ],
            ..Default::default()
        };
        record(&db, &a, "second", replacement).await.unwrap();
        let items = query(&db, &cfg, None, Page::default()).await.unwrap().0;
        assert_eq!(items.len(), 4);
        assert!(!json!(items).to_string().contains("Original"));
        record(
            &db,
            &a,
            "third",
            digest::Digest {
                facts: vec![Resolved("Resolved [take]: Done.".into())],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let items = query(&db, &cfg, None, Page::default()).await.unwrap().0;
        assert_eq!(items.len(), 3);
        let data = json!(items).to_string();
        assert!(
            data.contains("Dawn")
                && data.contains("Quieter")
                && data.contains("Find a route")
                && !data.contains("Check the clip")
        );
    }

    #[tokio::test]
    async fn withdrawal_needs_a_unique_decision_and_forgetting_cannot_restore_an_older_choice() {
        let (db, cfg, a) = setup().await;
        let facts = |facts| digest::Digest {
            facts,
            ..Default::default()
        };
        let old = || Decision("Decision [voice]: Echo.".into());
        let new = || Decision("Decision [voice]: Night.".into());
        let uncertain = || Withdrawn("We withdrew that decision.".into());
        record(
            &db,
            &a,
            "one",
            facts(vec![
                old(),
                Decision("Decision [art]: Rain.".into()),
                uncertain(),
            ]),
        )
        .await
        .unwrap();
        assert_eq!(
            query(&db, &cfg, None, Page::default())
                .await
                .unwrap()
                .0
                .len(),
            2
        );
        record(
            &db,
            &a,
            "two",
            facts(vec![
                new(),
                Withdrawn("Withdrawn [art]: Revisit it.".into()),
            ]),
        )
        .await
        .unwrap();
        let items = query(&db, &cfg, None, Page::default()).await.unwrap().0;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["text"], "Decision [voice]: Night.");
        remove(&db, &cfg, items[0]["id"].as_str().unwrap())
            .await
            .unwrap();
        record(
            &db,
            &a,
            "three",
            facts(vec![
                old(),
                new(),
                Decision("We chose the chime.".into()),
                uncertain(),
            ]),
        )
        .await
        .unwrap();
        assert!(
            query(&db, &cfg, None, Page::default())
                .await
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[tokio::test]
    async fn changed_round_drops_late_answers_and_forgetting_survives_repeated_reports() {
        let (db, mut cfg, mut a) = setup().await;
        let report = || digest::Digest {
            progress: Some("Mixing.".into()),
            facts: vec![Decision("We chose the first take.".into())],
            ..Default::default()
        };
        record(&db, &a, "first", report()).await.unwrap();
        let items = query(&db, &cfg, None, Page::default()).await.unwrap().0;
        let id = items.iter().find(|u| u["kind"] == "decision").unwrap()["id"]
            .as_str()
            .unwrap();
        cfg.hosts.clear();
        assert!(
            query(&db, &cfg, None, Page::default())
                .await
                .unwrap()
                .0
                .is_empty()
        );
        assert!(matches!(
            remove(&db, &cfg, id).await,
            Err(Failure::NotFound)
        ));
        cfg.hosts.push("stage".into());
        remove(&db, &cfg, id).await.unwrap();
        let old = a.clone();
        a.identity.session_id = "1/80.3/8".into();
        assert_eq!(thread(&a), thread(&old));
        assert!(current(&db, &a).await.unwrap().is_none());
        observe(&db, &[&a]).await.unwrap();
        record(&db, &old, "late", report()).await.unwrap();
        assert!(current(&db, &old).await.unwrap().is_none());
        record(&db, &a, "changed", report()).await.unwrap();
        let items = query(&db, &cfg, None, Page::default()).await.unwrap().0;
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|r| r["kind"] == "progress"));
        assert!(current(&db, &a).await.unwrap().is_some());
        a.identity.daemon_id.push_str("/reset");
        assert_ne!(thread(&old), thread(&a));
    }

    #[test]
    fn working_memory_rolls_older_turns_into_bounded_summary() {
        let wm = WorkingMemory::default();
        let mut compacted = 0usize;
        for i in 1..=15 {
            if wm
                .record(
                    "thread-1",
                    &format!("Question number {i} about topic-{i}"),
                    &format!("Answer number {i} covering detail-{i}"),
                )
                .is_some()
            {
                compacted += 1;
            }
        }
        assert!(compacted >= 1);
        let (summary, recent) = wm.load_with_summary("thread-1", 10);
        let summary = summary.expect("expected rolling summary after 15 turns");
        assert!(summary.contains("topic-1"));
        assert!(summary.len() <= 1200);
        assert!(recent.len() <= 10);
        assert!(recent.last().unwrap().0.contains("topic-15"));

        wm.set_summary("thread-1", "Earlier we covered topics 1 through 4.".into());
        let (updated, _) = wm.load_with_summary("thread-1", 10);
        assert_eq!(
            updated.as_deref(),
            Some("Earlier we covered topics 1 through 4.")
        );
    }
}
