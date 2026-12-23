pub(in crate::server) mod evidence;
mod requests;
use super::intent::{self, Intent};
use super::*;
use crate::{Ask, Turn, observer::agent_api::Question, store};
use futures_util::{StreamExt, stream};
use std::collections::HashSet;
use tokio::time::{Instant, timeout_at};

// Pins are ordered exactly as spoken. We retain no question or reply text.
// A list and the selected entry survive a detour independently of chat.
#[derive(Clone, Serialize, Deserialize, Default)]
struct Frame {
    pins: Vec<Pin>,
    selected: Option<usize>,
    asking: bool,
    evidence: String,
    // A coarse subject category helps resolve follow-ups without retaining
    // the spoken answer or sending prior names to the first model round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    report_kind: Option<evidence::Kind>,
    // Retain only opaque identities for agents we have yet to describe.
    #[serde(default)]
    remaining: Vec<String>,
    #[serde(default)]
    waiting_only: bool,
    #[serde(default)]
    catch_up: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Pin {
    thread: String,
    host: String,
    name: String,
    project: String,
    tab: String,
    prompts: Vec<String>,
    #[serde(default)]
    round: Option<String>,
}
impl Pin {
    fn matches(&self, s: &str) -> bool {
        intent::matches(s, &self.name, &self.project, &self.tab, &self.host)
    }
}
impl Frame {
    fn focused(&self) -> Option<&Pin> {
        self.pins.get(
            self.selected
                .or_else(|| (self.pins.len() == 1).then_some(0))?,
        )
    }
}

#[derive(Default)]
struct Context {
    past: Vec<Frame>,
    active: bool,
}

impl Context {
    async fn load(
        app: &App,
        cfg: &Workspace,
        channel: Option<&str>,
        previous: Option<&Value>,
    ) -> Result<Self> {
        let rows = sqlx::query_as::<_, (String, String, bool)>(
            "SELECT t.id,f.refs,t.seq=(SELECT max(seq) FROM turns WHERE owner IN
                (SELECT value FROM json_each(?1))) AS latest
            FROM work_focus f JOIN turns t ON t.id=f.turn_id
            WHERE t.owner IN (SELECT value FROM json_each(?1)) AND f.created BETWEEN unixepoch()-1199 AND unixepoch()
            ORDER BY latest DESC, (t.thread=?2) DESC, t.seq DESC LIMIT 24",
        )
        .bind(json!(app.access.companions()).to_string())
        .bind(channel)
        .fetch_all(app.work_db())
        .await?;
        let mut ctx = Context::default();
        let members = cfg.members();
        for (id, data, latest) in rows {
            let frame: Frame = serde_json::from_str(&data).map_err(|_| Failure::Database)?;
            if !frame.pins.iter().all(|r| members.contains(&r.host)) {
                // A missing peer must never shift "the second one" to an
                // unrelated, older list, even after a configuration change.
                break;
            }
            if ctx.past.is_empty() {
                ctx.active = latest || previous.is_some_and(|p| p["turn_id"] == id);
            }
            ctx.past.push(frame);
        }
        Ok(ctx)
    }

    fn subject(&self, app: &App, cfg: &Workspace, text: &str) -> Option<String> {
        let matches = self.subjects(app, cfg, text);
        if matches.len() == 1 {
            matches.into_iter().next()
        } else {
            None
        }
    }

    fn subjects(&self, app: &App, cfg: &Workspace, text: &str) -> Vec<String> {
        let spoken = format!(" {} ", intent::words(text));
        let mut matches = std::collections::BTreeSet::new();
        let mut consider = |label: &str| {
            let key = intent::words(label);
            if key.len() >= 2 && mentions_named_label(&spoken, label) {
                matches.insert(key);
            }
        };
        for pin in self.past.iter().flat_map(|frame| &frame.pins) {
            for label in [&pin.name, &pin.project, &pin.tab, &pin.host] {
                consider(label)
            }
        }
        if let Some(s) = app.sessions() {
            let members = cfg.members();
            for a in s.agents.iter().filter(|a| members.contains(&a.host)) {
                for label in [&a.task, &a.project, &a.tab, &a.host] {
                    consider(label)
                }
            }
        }
        matches.into_iter().take(4).collect()
    }

    fn find(&self, target: &str) -> Option<Frame> {
        for frame in &self.past {
            if target.is_empty() {
                return Some(frame.clone());
            }
            let mut options = frame
                .pins
                .iter()
                .enumerate()
                .filter(|(_, p)| p.matches(target));
            if let Some((i, _)) = options.next() {
                let mut f = frame.clone();
                f.selected = if options.next().is_some() {
                    None
                } else {
                    Some(i)
                };
                return Some(f);
            }
        }
        None
    }
}

pub(in crate::server) struct Response {
    text: String,
    frame: Option<Frame>,
    seen: Vec<String>,
    verbatim: bool,
}
impl Response {
    pub(in crate::server) fn plain(s: impl Into<String>) -> Self {
        Self {
            text: s.into(),
            frame: None,
            seen: vec![],
            verbatim: false,
        }
    }
    fn summary(s: impl Into<String>, frame: Frame) -> Self {
        Self {
            text: s.into(),
            frame: Some(frame),
            seen: vec![],
            verbatim: false,
        }
    }
    fn work(s: impl Into<String>, frame: Frame) -> Self {
        Self {
            text: s.into(),
            frame: Some(frame),
            seen: vec![],
            verbatim: true,
        }
    }
}

pub(in crate::server) async fn respond(
    app: &App,
    client: &Identity,
    input: Ask,
    answer: Response,
) -> Result<Turn> {
    app.workspace(client).ok_or(Failure::Forbidden)?;
    let user_text = input.text.clone();
    let reply_text = answer.text.clone();
    let kind = answer.frame.map_or(store::Kind::Private, |f| {
        store::Kind::Work(json!(f).to_string(), answer.seen)
    });
    let mut turn = store::create(
        app.work_db(),
        &client.id,
        false,
        input,
        answer.text,
        vec![],
        kind,
    )
    .await?;
    if app.tool_harness(client)
        && let Some(job) =
            app.working_memory
                .record(&turn.conversation_id, &user_text, &reply_text)
    {
        spawn_compaction(app, job);
    }
    // Reading a work question does not select a pending answer on this device.
    app.actions
        .context
        .show(&client.id, &turn.conversation_id, None);
    // Only exact verbatim reads (e.g. open prompts and source attribution)
    // require verbatim voice delivery. Synthesized summaries use normal
    // spoken delivery so non-streaming clients never trip the streaming guard.
    turn.verbatim = answer.verbatim;
    Ok(turn)
}

struct Row {
    a: Agent,
    questions: Vec<Question>,
    verified: bool,
}
impl Row {
    fn pin(&self) -> Pin {
        Pin {
            thread: thread(&self.a),
            host: self.a.host.clone(),
            name: self.a.task.clone(),
            project: self.a.project.clone(),
            tab: self.a.tab.clone(),
            prompts: self.questions.iter().map(Question::key).collect(),
            round: Some(round(&self.a)),
        }
    }
    fn waiting(&self) -> bool {
        !self.questions.is_empty() || self.a.state == "blocked"
    }
    fn matches(&self, t: &str) -> bool {
        intent::matches(t, &self.a.task, &self.a.project, &self.a.tab, &self.a.host)
    }
    fn label(&self, rows: &[&Row]) -> String {
        if rows.iter().any(|other| {
            !std::ptr::eq(*other, self) && other.a.task.eq_ignore_ascii_case(&self.a.task)
        }) {
            if rows.iter().any(|other| {
                !std::ptr::eq(*other, self)
                    && other.a.host == self.a.host
                    && other.a.task.eq_ignore_ascii_case(&self.a.task)
            }) {
                return format!("{} in {} on {}", self.a.task, self.a.tab, self.a.host);
            }
            return format!("{} on {}", self.a.task, self.a.host);
        }
        self.a.task.clone()
    }
}

struct Live {
    checked: usize,
    rows: Vec<Row>,
    missing: Vec<String>,
    partial: Vec<String>,
}

impl Live {
    async fn check(app: &App, cfg: &Workspace) -> Self {
        let mut live = Self {
            checked: 0,
            rows: vec![],
            missing: vec![],
            partial: vec![],
        };
        // Check membership on the same read-only grant used for questions.
        // A cached empty directory cannot prove that nobody needs attention.
        let deadline = Instant::now() + Duration::from_millis(1800);
        let routes = if let Some(fleet) = &cfg.reader {
            match timeout_at(deadline, fleet.discover()).await {
                Ok(Ok(routes)) => routes,
                _ => return live,
            }
        } else {
            cfg.hosts.iter().map(|h| (h.clone(), true)).collect()
        };
        let results = stream::iter(routes.into_iter().map(|(host, connected)| async move {
            let rows = if connected && cfg.active() {
                timeout_at(deadline, async {
                    match &cfg.reader {
                        Some(fleet) => fleet.inspect(&host).await,
                        None => app.actions.questions.inspect(&host).await,
                    }
                })
                .await
                .ok()
                .and_then(|r| r.ok())
            } else {
                None
            };
            (host, connected, rows)
        }))
        .buffered(8)
        .collect::<Vec<_>>()
        .await;
        let snapshot = app.sessions();
        let mut identities = HashSet::new();
        for (ref host, connected, result) in results {
            if !connected {
                live.missing.push(host.clone());
                continue;
            }
            let view = snapshot.as_ref().filter(|s| s.hosts.contains(host));
            let mut rows = match result {
                Some(rows) => rows
                    .into_iter()
                    .map(|(a, questions)| Row {
                        a,
                        questions,
                        verified: true,
                    })
                    .collect::<Vec<_>>(),
                _ => match view {
                    Some(s) => {
                        live.partial.push(host.clone());
                        s.agents
                            .iter()
                            .filter(|a| a.host == *host)
                            .cloned()
                            .map(|a| Row {
                                a,
                                questions: vec![],
                                verified: false,
                            })
                            .collect()
                    }
                    None => {
                        live.missing.push(host.clone());
                        continue;
                    }
                },
            };
            live.checked += 1;
            for row in &mut rows {
                // Preserve any observer gap nonce for this exact incarnation.
                if let Some(a) = view.and_then(|s| {
                    s.agents.iter().find(|a| {
                        a.host == *host
                            && a.identity.session_id == row.a.identity.session_id
                            && a.identity
                                .daemon_id
                                .starts_with(&format!("{}/", row.a.identity.daemon_id))
                    })
                }) {
                    row.a.identity = a.identity.clone();
                }
            }
            // A hub can expose a loopback route to the same daemon.
            live.rows.extend(rows.into_iter().filter(|r| {
                !r.a.harness.is_empty()
                    && r.a.state != "exited"
                    && identities.insert(session_key(&r.a))
            }));
        }
        // An agent name or host isn't a priority signal. Surface pending
        // input first, then active work with recent, verified evidence.
        // A failed optional ranking query must not hide a live question.
        let recent = ledger::recent_reports(app.work_db(), cfg)
            .await
            .unwrap_or_default();
        live.rows.sort_by_cached_key(|row| {
            let a = &row.a;
            let priority = if row.waiting() {
                0
            } else if a.state == "working" {
                1
            } else {
                2
            };
            let report = if priority == 1 {
                recent.get(&round(a)).copied()
            } else {
                None
            };
            (
                priority,
                std::cmp::Reverse(report),
                a.task.clone(),
                a.host.clone(),
                a.tab.clone(),
                a.identity.session_id.clone(),
            )
        });
        live
    }
    fn coverage(&self) -> String {
        let mut s = String::new();
        if !self.missing.is_empty() {
            s.push_str(&format!(" I couldn't reach {}.", self.missing.join(", ")))
        }
        if !self.partial.is_empty() {
            s.push_str(&format!(
                " I couldn't verify questions on {}.",
                self.partial.join(", ")
            ))
        }
        s
    }
}

pub(in crate::server) async fn resolve(
    app: &App,
    client: &Identity,
    input: &Ask,
    previous: Option<&Value>,
) -> Result<Option<Response>> {
    let Some(cfg) = app.workspace(client) else {
        return Ok(None);
    };
    if app.actions.assistants.is_some()
        && super::super::assistants::route(app, client, input)
            .await?
            .is_some()
    {
        return Ok(None);
    }
    if let Some(answer) = preferences::handle(app, cfg, client, &input.text).await? {
        return Ok(Some(Response::plain(answer)));
    }
    if cfg.harness.is_some() {
        // Explicit thread settings are writes and stay outside the model.
        // All ordinary work questions go to the same native tool catalog.
        if let Some(intent) = intent::setting(&input.text) {
            return Ok(Some(
                answer(app, client, cfg, Context::default(), intent).await?,
            ));
        }
        return Ok(None);
    }
    let mut ctx = Context::load(app, cfg, input.conversation_id.as_deref(), previous).await?;
    // Keep the existing review path for clients that can actually answer.
    // A companion with read-only access can still hear the open question.
    let read_only = !client.can(Scope::Questions)
        && matches!(
            super::super::questions::parse(&input.text),
            Some(super::super::questions::Intent::Read(false))
        );
    let intent = read_only
        .then(|| Intent::Question(String::new(), false))
        .or_else(|| intent::parse(&input.text, ctx.active))
        .or_else(|| intent::recollection(&input.text, || ctx.subject(app, cfg, &input.text)))
        .or_else(|| {
            if ctx.active && ctx.find(&input.text).is_some() {
                Some(Intent::Follow(input.text.clone()))
            } else {
                None
            }
        });
    let intent = match intent {
        Some(intent) => intent,
        None if ctx.active && intent::refers_back(&input.text) => {
            // Only the requested kind can come from the model. The thread,
            // question and quoted evidence always come from this workspace.
            let view = super::super::conversation::work_reference(app, &input.text).await;
            match view.as_deref() {
                Some("status") => Intent::Follow(String::new()),
                Some("question") => Intent::Question(String::new(), false),
                Some("options") => Intent::Options,
                Some("source") => Intent::Source,
                Some("decisions") => Intent::Past("decision", String::new()),
                Some("open") => Intent::Past("open", String::new()),
                Some("history") => Intent::Past("history", String::new()),
                _ => {
                    return Ok(Some(Response::work(
                        "Should I check their status, read the question, or look up a past report?",
                        ctx.find("").unwrap_or_default(),
                    )));
                }
            }
        }
        None => return Ok(None),
    };
    if matches!(intent, Intent::Source) && !ctx.active {
        return Ok(None);
    }
    // A generic "where were we" follows the last subject across devices,
    // even when the receiving device already has an older open conversation.
    if matches!(intent, Intent::Resume) {
        if input.conversation_id.is_some() {
            ctx = Context::load(app, cfg, None, None).await?;
        }
        let last_is_work: Option<bool> = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM work_focus f
            WHERE f.turn_id=t.id AND f.created>unixepoch()-1200) FROM turns t
            WHERE t.owner IN (SELECT value FROM json_each(?)) ORDER BY t.seq DESC LIMIT 1",
        )
        .bind(json!(app.access.companions()).to_string())
        .fetch_optional(app.work_db())
        .await?;
        if ctx.past.is_empty()
            || (last_is_work != Some(true) && !intent::words(&input.text).contains("work"))
        {
            return Ok(None);
        }
    }
    if let Intent::Overview(target) | Intent::Follow(target) | Intent::Question(target, _) = &intent
        && !target.is_empty()
        && ctx.find(target).is_none()
        && !app.sessions().is_some_and(|s| {
            let members = cfg.members();
            s.agents.iter().any(|a| {
                members.contains(&a.host)
                    && intent::matches(target, &a.task, &a.project, &a.tab, &a.host)
            })
        })
    {
        let words = intent::words(&input.text);
        // An unrelated “what about …?” can be a new public subject. Keep
        // explicit work corrections private even when the label is unknown.
        if words.contains("back to ") || words.contains("i meant ") || words.starts_with("on ") {
            return Ok(Some(Response::plain(
                "I couldn't match that name to a work thread. Which agent or project do you mean?",
            )));
        }
        return Ok(None);
    }
    Ok(Some(answer(app, client, cfg, ctx, intent).await?))
}

// Only read intents are represented here. A fabricated target cannot direct
// a model to an agent, and no transcript ever comes back through this call.
pub(in crate::server) async fn read_only(
    app: &App,
    client: &Identity,
    input: Ask,
    view: &str,
    target: Option<String>,
) -> Result<Turn> {
    let cfg = app.workspace(client).ok_or(Failure::Forbidden)?;
    let target = intent::words(target.as_deref().unwrap_or(""));
    let spoken = format!(" {} ", intent::words(&input.text));
    if !target.is_empty() && (target.len() > 128 || !spoken.contains(&format!(" {target} "))) {
        return respond(
            app,
            client,
            input,
            Response::plain("Which agent or project do you mean?"),
        )
        .await;
    }
    let ctx = Context::load(app, cfg, input.conversation_id.as_deref(), None).await?;
    let target = if target.is_empty() {
        ctx.subject(app, cfg, &input.text).unwrap_or_default()
    } else {
        target
    };
    let request = match view {
        "overview" => Intent::Overview(target),
        "waiting" => Intent::Waiting(target),
        "question" => Intent::Question(target, false),
        "history" => Intent::Past("history", target),
        "decisions" => Intent::Past("decision", target),
        "open" => Intent::Past("open", target),
        "resume" => Intent::Follow(target),
        _ => return Err(Failure::BadInput),
    };
    let out = answer(app, client, cfg, ctx, request).await?;
    respond(app, client, input, out).await
}

async fn answer(
    app: &App,
    client: &Identity,
    cfg: &Workspace,
    ctx: Context,
    request: Intent,
) -> Result<Response> {
    use Intent::*;
    let mut frame = ctx.find("").unwrap_or_default();
    let request = if frame.catch_up && matches!(request, More) {
        CatchUp
    } else {
        request
    };
    match request {
        Source => {
            if frame.evidence.is_empty() {
                return Ok(Response::plain("I don't have a source for that yet."));
            }
            return Ok(Response::work(frame.evidence.clone(), frame));
        }
        Past(kind, target) => return past(app, cfg, &frame, kind, &target).await,
        CatchUp => {
            let items = ledger::notices(app, client, "catch_up").await?;
            let missing = ledger::missing_catch_up_hosts(app, cfg).await?;
            let gap = (!missing.is_empty())
                .then(|| format!("I couldn't check your catch-up on {}.", missing.join(", ")));
            if items.is_empty() {
                return Ok(Response::plain(gap.unwrap_or_else(|| {
                    "No new updates from the threads in your catch-up.".into()
                })));
            }
            let mut f = Frame {
                catch_up: true,
                evidence: "Those changes came from your SIDE2 activity feed.".into(),
                ..Default::default()
            };
            let mut seen = vec![];
            let mut lines = vec![];
            for item in items.iter().take(3) {
                let s = |k: &str| item[k].as_str().unwrap_or("").to_owned();
                f.pins.push(Pin {
                    thread: s("thread"),
                    name: s("task"),
                    host: s("host"),
                    project: s("project"),
                    tab: s("tab"),
                    prompts: vec![],
                    round: item["round"].as_str().map(str::to_string),
                });
                lines.push(s("text"));
                if let Some(at) = item["created_at"].as_i64() {
                    f.evidence.push_str(&format!(
                        " I saw the change for {} on {} on {}.",
                        s("task"),
                        s("host"),
                        when(app, at)
                    ));
                }
                seen.push(s("watch_id"));
            }
            if items.len() > 3 {
                lines.push(format!("There are {} more.", items.len() - 3));
            }
            if let Some(line) = gap {
                lines.push(line)
            }
            return Ok(Response {
                text: lines.join(" "),
                frame: Some(f),
                seen,
                verbatim: false,
            });
        }
        _ => {}
    }
    let live = Live::check(app, cfg).await;
    let all_down = live.checked == 0;
    if all_down {
        frame.evidence = format!("I couldn't check the SIDE2 fleet on {}.", when(app, now()));
        return Ok(Response::work(
            "I can't check the agents right now. I can look for a saved report.",
            frame,
        ));
    }
    let rows: Vec<_> = live.rows.iter().collect();
    match request {
        More => {
            if frame.remaining.is_empty() {
                return Ok(Response::work(
                    format!("That's everyone on that list.{}", live.coverage()),
                    frame,
                ));
            }
            // Do not add a newcomer, lose the original order, or substitute a
            // new session that happens to use the same name.
            let next = frame
                .remaining
                .iter()
                .filter_map(|id| {
                    rows.iter()
                        .copied()
                        .find(|row| thread(&row.a) == *id && (!frame.waiting_only || row.waiting()))
                })
                .collect::<Vec<_>>();
            let skipped = next.len() < frame.remaining.len();
            let mut result = overview(app, &live, next, frame.waiting_only).await?;
            if skipped {
                result
                    .text
                    .push_str(" Some of the original entries are no longer on that list.");
            }
            Ok(result)
        }
        Waiting(target) => {
            let candidates = rows
                .into_iter()
                .filter(|r| target.is_empty() || r.matches(&target))
                .collect::<Vec<_>>();
            if !target.is_empty() && candidates.is_empty() {
                return Ok(Response::plain(format!(
                    "I couldn't match that agent or project.{}",
                    live.coverage()
                )));
            }
            if !target.is_empty() && candidates.iter().all(|r| !r.waiting()) {
                let checked = candidates.iter().all(|r| r.verified)
                    && live.missing.is_empty()
                    && live.partial.is_empty();
                let text = if checked {
                    "I don't see a request for your input there."
                } else {
                    "I couldn't verify the open questions there."
                };
                return Ok(Response::work(
                    format!("{text}{}", live.coverage()),
                    Frame {
                        pins: candidates.iter().take(3).map(|r| r.pin()).collect(),
                        evidence: format!(
                            "I checked that group in SIDE2 on {}.{}",
                            when(app, now()),
                            live.coverage()
                        ),
                        ..Default::default()
                    },
                ));
            }
            overview(
                app,
                &live,
                candidates.into_iter().filter(|r| r.waiting()).collect(),
                true,
            )
            .await
        }
        Overview(target) => {
            let matching = rows
                .into_iter()
                .filter(|r| {
                    if target.is_empty() {
                        r.waiting() || r.a.state == "working"
                    } else {
                        r.matches(&target)
                    }
                })
                .collect::<Vec<_>>();
            if !target.is_empty() && matching.is_empty() {
                return Ok(Response::plain(format!(
                    "I couldn't find that team.{}",
                    live.coverage()
                )));
            }
            overview(app, &live, matching, false).await
        }
        Configure(mode, target) => {
            let candidates = rows
                .into_iter()
                .filter(|r| r.matches(&target))
                .collect::<Vec<_>>();
            let [only] = candidates.as_slice() else {
                return Ok(Response::plain("Which exact agent and host should I use?"));
            };
            let pin = only.pin();
            if !app
                .sessions()
                .is_some_and(|view| view.agents.iter().any(|a| thread(a) == pin.thread))
            {
                return Ok(Response::plain(
                    "I couldn't verify that thread. I left the setting alone.",
                ));
            }
            ledger::change(app.work_db(), cfg, &pin.thread, mode).await?;
            let response = match mode {
                ledger::Mode::Notify => {
                    format!("I'll put changes from {} in your silent inbox.", pin.name)
                }
                ledger::Mode::CatchUp => format!(
                    "I'll mention changes from {} when you ask me to catch you up.",
                    pin.name
                ),
                ledger::Mode::Quiet => format!("I'll keep {} quiet.", pin.name),
            };
            Ok(Response::plain(response))
        }
        Ordinal(index, question) => {
            if index >= frame.pins.len() {
                return Ok(Response::work("I didn't mention that many agents.", frame));
            }
            frame.selected = Some(index);
            let detail = if question || frame.asking {
                Detail::Question
            } else {
                Detail::Status
            };
            follow(app, &live, frame, detail).await
        }
        Options => follow(app, &live, frame, Detail::Options).await,
        Resume => follow(app, &live, frame, Detail::Status).await,
        Question(_, _) | Follow(_) => {
            let (target, question, new) = match request {
                Question(t, n) => (t, true, n),
                Follow(t) => (t, false, false),
                _ => unreachable!(),
            };
            if !target.is_empty() {
                if let Some(earlier) = ctx.find(&target) {
                    frame = earlier;
                    if frame.selected.is_none() {
                        frame.pins.retain(|p| p.matches(&target));
                    }
                } else {
                    let choices = rows
                        .into_iter()
                        .filter(|r| r.matches(&target))
                        .collect::<Vec<_>>();
                    if !question {
                        return overview(app, &live, choices, false).await;
                    }
                    frame = Frame {
                        pins: choices.iter().map(|r| r.pin()).collect(),
                        asking: true,
                        ..Default::default()
                    };
                }
            } else if frame.pins.is_empty() && question {
                frame.pins = rows
                    .iter()
                    .filter(|r| r.waiting())
                    .map(|r| r.pin())
                    .collect();
            }
            let asking = question || frame.asking && !target.is_empty();
            let detail = if new {
                Detail::Fresh
            } else if asking {
                Detail::Question
            } else {
                Detail::Status
            };
            follow(app, &live, frame, detail).await
        }
        _ => unreachable!(),
    }
}

// Speak short source markers as ordinary language. The evidence and the
// inspection view always keep the complete sentence and its original label.
fn excerpt(line: &str) -> &str {
    if let Some((key, body)) = line.split_once(": ")
        && (digest::topic(line).is_some()
            || matches!(
                key.to_ascii_lowercase().as_str(),
                "progress" | "update" | "decision" | "open" | "blocked"
            ))
        && !body.is_empty()
    {
        body
    } else {
        line
    }
}

async fn describe(app: &App, row: &Row, label: &str) -> Result<(String, String)> {
    let a = &row.a;
    let checked = when(app, now());
    let location = format!("{} on {}", a.tab, a.host);
    let status = format!("On {checked}, I checked SIDE2 activity for {location}.");
    if !row.questions.is_empty() {
        let n = row.questions.iter().map(|q| q.parts().len()).sum::<usize>();
        let what = if n == 1 {
            "one question".into()
        } else {
            format!("{n} questions")
        };
        return Ok((
            format!("{label} has {what} for you."),
            format!("On {checked}, SIDE2 showed {what} in {location}."),
        ));
    }
    if row.waiting() {
        return Ok((format!("{label} needs input."), status));
    }
    let state = match a.state.as_str() {
        "working" => "is active",
        "idle" => "is idle",
        _ => "has no reported activity",
    };
    if let Some((at, report)) = ledger::current(app.work_db(), a).await? {
        let ago = when(app, at);
        let source = format!("{status} I first saw that agent's report on {ago}.");
        // A report is attributed, never treated as a successful operation.
        let prefix = if (0..=900).contains(&(now() - at)) {
            format!("{label} reported")
        } else {
            format!("{label} {state}. On {ago} I saw this report")
        };
        return Ok((format!("{prefix}, “{}”", excerpt(&report)), source));
    }
    Ok((
        format!("{label} {state}. I don't have a progress update."),
        status,
    ))
}

async fn overview(app: &App, live: &Live, rows: Vec<&Row>, waiting: bool) -> Result<Response> {
    if rows.is_empty() {
        let s = if waiting {
            if live.partial.is_empty() && live.missing.is_empty() {
                "I didn't find anyone waiting on the hosts I checked."
            } else {
                "I can't verify who's waiting everywhere."
            }
        } else {
            "I didn't find any matching active agents."
        };
        return Ok(Response::work(
            format!("{s}{}", live.coverage()),
            Frame {
                evidence: format!(
                    "I checked SIDE2 on {}.{}",
                    when(app, now()),
                    live.coverage()
                ),
                ..Default::default()
            },
        ));
    }
    let mut frame = Frame {
        asking: waiting,
        waiting_only: waiting,
        remaining: rows.iter().skip(3).map(|r| thread(&r.a)).collect(),
        ..Default::default()
    };
    let mut lines = vec![];
    let mut evidence = vec![];
    for row in rows.iter().take(3) {
        let (line, why) = describe(app, row, &row.label(&rows)).await?;
        lines.push(line);
        evidence.push(why);
        frame.pins.push(row.pin());
    }
    if rows.len() > 3 {
        lines.push(format!("There are {} more.", rows.len() - 3))
    }
    frame.evidence = evidence.join(" ") + &live.coverage();
    Ok(Response::work(lines.join(" ") + &live.coverage(), frame))
}

enum Detail {
    Status,
    Question,
    Fresh,
    Options,
}

async fn follow(app: &App, live: &Live, mut frame: Frame, detail: Detail) -> Result<Response> {
    let question = !matches!(detail, Detail::Status);
    let new = matches!(detail, Detail::Fresh);
    let mut selected = frame.selected;
    if selected.is_none() {
        let relevant = frame
            .pins
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                !question
                    || !p.prompts.is_empty()
                    || live
                        .rows
                        .iter()
                        .any(|r| thread(&r.a) == p.thread && r.waiting())
            })
            .collect::<Vec<_>>();
        selected = match relevant.as_slice() {
            [(n, _)] => Some(*n),
            _ if frame.pins.len() == 1 => Some(0),
            _ => None,
        };
    }
    if frame.pins.is_empty() {
        return Ok(Response::plain(format!(
            "I couldn't find a matching agent or question.{}",
            live.coverage()
        )));
    }
    let Some(index) = selected else {
        let names = frame
            .pins
            .iter()
            .take(3)
            .map(|r| format!("{} on {}", r.name, r.host))
            .collect::<Vec<_>>();
        frame.asking = question;
        if !question && frame.pins.len() > 1 {
            let ordered = frame
                .pins
                .iter()
                .filter_map(|p| live.rows.iter().find(|r| thread(&r.a) == p.thread))
                .collect::<Vec<_>>();
            if ordered.len() == frame.pins.len() {
                return overview(app, live, ordered, false).await;
            }
        }
        return Ok(Response::work(
            format!("Which one did you mean, {}?", names.join(" or ")),
            frame,
        ));
    };
    frame.selected = Some(index);
    frame.asking = question;
    let Some(p) = frame.focused().cloned() else {
        return Ok(Response::plain("Which agent do you mean?"));
    };
    let Some(row) = live.rows.iter().find(|r| thread(&r.a) == p.thread) else {
        let text = if live.missing.contains(&p.host) || live.partial.contains(&p.host) {
            format!("I can't check {} on {} right now.", p.name, p.host)
        } else {
            format!(
                "I can't find the original {} session on {}.",
                p.name, p.host
            )
        };
        frame.evidence = text.clone();
        return Ok(Response::work(text, frame));
    };
    if !question {
        let (text, why) = describe(app, row, &row.a.task).await?;
        frame.evidence = why;
        return Ok(Response::work(text, frame));
    }
    if !row.verified {
        frame.evidence = format!("I couldn't reach the prompt list on {}.", p.host);
        return Ok(Response::work(
            format!("I can't verify the question on {} right now.", p.host),
            frame,
        ));
    }
    let fresh = row.pin();
    frame.evidence = format!(
        "On {}, I checked the open SIDE2 questions in the {} tab on {}.",
        when(app, now()),
        fresh.tab,
        fresh.host
    );
    let advanced = p.round.is_some() && p.round != fresh.round;
    if !new
        && (advanced
            || (!p.prompts.is_empty() && !p.prompts.iter().all(|k| fresh.prompts.contains(k))))
    {
        let text = if advanced && !fresh.prompts.is_empty() {
            "That agent has started another round. Ask me to read the new question."
        } else if advanced && p.prompts.is_empty() {
            "That agent has started another round. I don't see an open question now."
        } else if fresh.prompts.is_empty() {
            "That question has closed. I can't tell how it was resolved."
        } else {
            "The original question is no longer there. There's a new one. Ask me to read the new question."
        };
        // The tool harness has no override for a stale question. Announce
        // the change now, then pin this replacement only for a later turn.
        if app
            .awareness
            .as_ref()
            .is_some_and(|cfg| cfg.harness.is_some())
        {
            frame.pins[index] = fresh;
        }
        return Ok(Response::work(text, frame));
    }
    if row.questions.is_empty() {
        return Ok(Response::work(
            format!("I couldn't find an open question for {}.", fresh.name),
            frame,
        ));
    }
    let current = row
        .questions
        .iter()
        .filter(|q| new || p.prompts.is_empty() || p.prompts.contains(&q.key()))
        .collect::<Vec<_>>();
    if matches!(detail, Detail::Options) {
        let reply = match current.as_slice() {
            [only] => only.options().unwrap_or_else(|| {
                "There are no short listed choices. Open the question in SIDE2.".into()
            }),
            _ => "There are several questions. Open them in SIDE2 to see all the choices.".into(),
        };
        // A second prompt can arrive while an earlier one is being read.
        // Looking up its choices must not silently expand the original set.
        if p.prompts.is_empty() {
            frame.pins[index] = fresh;
        }
        return Ok(Response::work(reply, frame));
    }
    let parts = current.iter().flat_map(|q| q.parts()).collect::<Vec<_>>();
    if parts.len() > 8 || parts.iter().map(|s| s.len()).sum::<usize>() > 1600 {
        return Ok(Response::work(
            format!(
                "{} has a long question for you. Open the {} tab on {} to read it in full.",
                fresh.name, fresh.tab, fresh.host
            ),
            frame,
        ));
    }
    let text = if parts.len() == 1 {
        format!("{} asked, “{}”", fresh.name, parts[0])
    } else {
        format!(
            "{} asked {} questions. {}",
            fresh.name,
            parts.len(),
            parts
                .iter()
                .enumerate()
                .map(|(n, q)| format!("{}. {q}", n + 1))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    if new || p.prompts.is_empty() {
        frame.pins[index] = fresh
    }
    Ok(Response::work(text, frame))
}

async fn past(
    app: &App,
    cfg: &Workspace,
    frame: &Frame,
    kind: &str,
    target: &str,
) -> Result<Response> {
    let pinned = target.is_empty().then(|| frame.focused()).flatten();
    if target.is_empty() && pinned.is_none() {
        return Ok(Response::plain("Which project should I look back at?"));
    }
    let rows = ledger::recall(
        app.work_db(),
        cfg,
        ledger::Filter {
            key: pinned.map(|p| &p.thread[..]),
            kind,
            target,
        },
    )
    .await?;
    let mut lines = vec![];
    let mut saved = Frame::default();
    let mut sources = Vec::new();
    let mut previous = None;
    for r in rows {
        let get = |k: &str| r[k].as_str().unwrap_or("");
        let at = when(app, r["observed_at"].as_i64().unwrap_or_default());
        let source = (get("thread").to_owned(), at.clone());
        if previous.as_ref() != Some(&source) {
            lines.push(format!("On {at}, I saw this from {}.", get("name")));
            previous = Some(source);
        }
        let line = get("text");
        let topic = digest::topic(line)
            .map(|t| format!(" about {t}"))
            .unwrap_or_default();
        let prefix = match get("kind") {
            "decision" => format!("The decision{topic} was "),
            "open" => format!("The open issue{topic} was "),
            _ => String::new(),
        };
        lines.push(format!("{prefix}“{}”", excerpt(line)));
        let why = format!(
            "I saved that from a SIDE2 report in the {} tab on {} on {at}.",
            get("tab"),
            get("host")
        );
        if !sources.contains(&why) {
            sources.push(why)
        }
        if !saved.pins.iter().any(|p| p.thread == get("thread")) {
            saved.pins.push(Pin {
                thread: get("thread").into(),
                host: get("host").into(),
                name: get("name").into(),
                project: get("project").into(),
                tab: get("tab").into(),
                prompts: vec![],
                round: None,
            });
        }
    }
    if lines.is_empty() {
        return Ok(Response::plain("I don't have a saved report for that."));
    }
    saved.evidence = sources.join(" ");
    Ok(Response::work(lines.join(" "), saved))
}
