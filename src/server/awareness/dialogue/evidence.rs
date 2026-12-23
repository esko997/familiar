//! The bridge from local read tools (SIDE2, Handbook, SilverBullet memory)
//! to the Familiar inquiry harness. Real session identities and question keys
//! never cross this boundary; IDs such as a2 are local to one turn.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use tokio::sync::OnceCell;

use super::requests::{InspectDetail, ScopeOfList};
pub(in crate::server) use super::requests::{Kind, Read};

// Labels can come from untrusted agent sessions. Only a short display
// name may cross the boundary, never a path, handle or credential.
fn display(value: &str) -> &str {
    if value.len() <= 96 && digest::eligible(&format!("Name {}", value.replace('_', "-"))) {
        value
    } else {
        "[withheld]"
    }
}

struct Support {
    pin: Pin,
    kind: Option<Kind>,
    why: String,
}

pub(in crate::server) struct Observation {
    pub data: Value,
    pub state: &'static str,
    pub reports: usize,
    pub gaps: usize,
    support: Vec<(String, Support)>,
    references: Vec<(String, Pin)>,
    order: Option<(Vec<String>, bool)>,
    extra_why: Option<String>,
}

impl Observation {
    pub fn empty(state: &'static str) -> Self {
        Self {
            data: json!({"state":state,"items":[]}),
            state,
            support: Vec::new(),
            references: vec![],
            reports: 0,
            gaps: 0,
            order: None,
            extra_why: None,
        }
    }

    pub fn count(&self) -> usize {
        self.support.len()
    }

    fn add(&mut self, mut data: Value, id: String, pin: Pin, why: String) {
        data["id"] = json!(id);
        let kind = match data["kind"].as_str() {
            Some("decision") => Some(Kind::Decision),
            Some("progress") => Some(Kind::Progress),
            Some("open") => Some(Kind::Open),
            _ => None,
        };
        self.data["items"].as_array_mut().unwrap().push(data);
        self.support.push((id, Support { pin, why, kind }));
    }

    fn coverage(&mut self, live: &Live) {
        self.gaps = live.partial.len() + live.missing.len();
        let mut cov = json!({
            "checked_routes": live.checked,
            "unreachable": live.missing.len(),
            "unverified_questions": live.partial.len()
        });
        if !live.missing.is_empty() {
            cov["unreachable_hosts"] = json!(
                live.missing
                    .iter()
                    .map(|h| display(h))
                    .collect::<Vec<_>>()
            );
        }
        if !live.partial.is_empty() {
            cov["partial_hosts"] = json!(
                live.partial
                    .iter()
                    .map(|h| display(h))
                    .collect::<Vec<_>>()
            );
        }
        self.data["coverage"] = cov;
        self.data["checked_at"] = json!(now());
    }
}

pub(in crate::server) struct Session<'a> {
    app: &'a App,
    client: &'a Identity,
    cfg: &'a Workspace,
    text: &'a str,
    ctx: Context,
    live: OnceCell<Live>,
    support: BTreeMap<String, Support>,
    references: BTreeMap<String, Pin>,
    extra_evidence: Vec<String>,
    order: Option<(Vec<String>, bool)>,
    gap: bool,
    no_result: Option<&'static str>,
    default_target: Option<String>,
}

enum Target<'a> {
    Group,
    Label(&'a str),
    Pinned(&'a Pin),
}

impl Target<'_> {
    fn accepts(&self, row: &Row) -> bool {
        match self {
            Self::Group => true,
            Self::Label(s) => row.matches(s),
            Self::Pinned(p) => thread(&row.a) == p.thread,
        }
    }
}

impl<'a> Session<'a> {
    pub async fn open(
        app: &'a App,
        client: &'a Identity,
        cfg: &'a Workspace,
        ask: &'a Ask,
    ) -> Result<Self> {
        Ok(Self {
            app,
            client,
            cfg,
            text: &ask.text,
            ctx: Context::load(app, cfg, ask.conversation_id.as_deref(), None).await?,
            live: OnceCell::new(),
            support: BTreeMap::new(),
            references: BTreeMap::new(),
            extra_evidence: Vec::new(),
            order: None,
            gap: false,
            no_result: None,
            default_target: None,
        })
    }

    pub fn hint(&self) -> String {
        let labels: Vec<String> = self
            .ctx
            .subjects(self.app, self.cfg, self.text)
            .into_iter()
            .filter(|s| display(s) == s)
            .collect();
        let mention = match labels.as_slice() {
            [] => String::new(),
            [only] => format!(" Known label in this message: {}.", json!(only)),
            many => format!(
                " Known labels in this message: {}.",
                many.iter()
                    .map(|s| json!(s).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let Some(last) = self.ctx.past.first() else {
            return mention.trim().to_owned();
        };
        let mut parts = Vec::new();
        if let Some(pin) = last.focused() {
            parts.push(format!(
                "Last focused agent: {} on {} (target focus).",
                display(&pin.name),
                display(&pin.host)
            ));
        } else if !last.pins.is_empty() {
            let names: Vec<String> = last
                .pins
                .iter()
                .take(4)
                .enumerate()
                .map(|(i, p)| format!("p{}={}", i + 1, display(&p.name)))
                .collect();
            parts.push(format!("Recent agents in spoken order: {}.", names.join(", ")));
        }
        if !last.remaining.is_empty() {
            parts.push("More agents available via fleet_overview scope more.".into());
        }
        if !mention.is_empty() {
            parts.push(mention.trim().to_owned());
        }
        parts.join(" ")
    }

    fn target<'b>(&'b self, target: Option<&'b str>) -> Option<Target<'b>> {
        let Some(s) = target else {
            return Some(Target::Group);
        };
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("fleet") || s.eq_ignore_ascii_case("all") {
            return Some(Target::Group);
        }
        if let Some(support) = self.support.get(s) {
            return Some(Target::Pinned(&support.pin));
        }
        if let Some(pin) = self.references.get(s) {
            return Some(Target::Pinned(pin));
        }
        if s == "focus" {
            return self.ctx.past.first()?.focused().map(Target::Pinned);
        }
        if let Some(i) = s.strip_prefix('p').and_then(|n| n.parse::<usize>().ok()) {
            return self
                .ctx
                .past
                .first()?
                .pins
                .get(i.checked_sub(1)?)
                .map(Target::Pinned);
        }
        let key = intent::words(s);
        if key.is_empty() || key.len() > 128 {
            return None;
        }
        // Accept labels from the current utterance, recent conversation pins,
        // or known live fleet hosts/projects/agents so multi-turn follow-ups work naturally.
        let in_text =
            format!(" {} ", intent::words(self.text)).contains(&format!(" {key} "));
        let in_past = self
            .ctx
            .past
            .iter()
            .flat_map(|f| &f.pins)
            .any(|p| p.matches(s));
        let in_members = self.cfg.members().iter().any(|h| intent::words(h) == key);
        let in_live = self.app.sessions().is_some_and(|view| {
            let members = self.cfg.members();
            view.agents.iter().any(|a| {
                members.contains(&a.host)
                    && intent::matches(s, &a.task, &a.project, &a.tab, &a.host)
            })
        });
        if in_text || in_past || in_members || in_live {
            return Some(Target::Label(s));
        }
        None
    }

    pub fn bind(&self, call: &mut Read) {
        let (history, has_query) = match call {
            Read::SearchWork { query, .. } => (true, query.is_some()),
            _ => (false, false),
        };
        let target = match call {
            Read::FleetOverview {
                scope: ScopeOfList::All | ScopeOfList::Waiting,
                target: None,
            } => return,
            Read::FleetOverview {
                scope: ScopeOfList::More | ScopeOfList::Previous,
                ..
            }
            | Read::InspectAgent { .. }
            | Read::WorkSource {}
            | Read::SearchHandbook { .. }
            | Read::SearchMemory { .. }
            | Read::RememberFact { .. }
            | Read::RecallMemory { .. }
            | Read::ForgetFact { .. }
            | Read::McpCall { .. }
            | Read::WebSearch { .. } => return,
            Read::SearchWork { target, .. } | Read::FleetOverview { target, .. } => target,
        };
        if let Some(value) = target {
            *target = Some(value.trim().to_owned());
        } else if has_query {
            return;
        } else if let Some(bound) = &self.default_target {
            *target = Some(bound.clone());
        } else if history
            && self.ctx.active
            && self.ctx.past.first().and_then(Frame::focused).is_some()
        {
            *target = Some("focus".into());
        }
        if target.as_deref() == Some("fleet") {
            *target = None;
        }
    }

    pub fn set_scope(&mut self, first: Option<&Read>) {
        if let Some(call) = first
            && matches!(
                call,
                Read::FleetOverview { .. } | Read::InspectAgent { .. } | Read::SearchWork { .. }
            )
        {
            self.default_target = Some(call.target().unwrap_or("fleet").to_owned());
        }
    }

    pub async fn read(&self, call: &Read, serial: usize) -> Result<Observation> {
        if !self.cfg.active() {
            return Err(Failure::Forbidden);
        }
        match call {
            Read::WorkSource {} => {
                let mut out = Observation::empty("ok");
                let evidence = self
                    .ctx
                    .past
                    .first()
                    .map(|f| f.evidence.as_str())
                    .filter(|s| !s.is_empty());
                out.data = match evidence {
                    Some(text) => json!({"state": "ok", "provenance": text}),
                    None => json!({"state": "empty", "provenance": "No recorded work source from a prior turn yet."}),
                };
                return Ok(out);
            }
            Read::SearchHandbook { query } => {
                let data = crate::server::handbook::query_tool(self.app, query).await?;
                let empty = data["state"] == "empty";
                let mut out = Observation::empty(if empty { "empty" } else { "ok" });
                out.data = data;
                out.reports = out.data["hits"].as_array().map_or(0, Vec::len);
                out.extra_why = Some(format!(
                    "I checked the local Generix Handbook on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::SearchMemory { query } => {
                let data = crate::server::library::query_tool(self.app, query).await?;
                let empty = data["state"] == "empty";
                let mut out = Observation::empty(if empty { "empty" } else { "ok" });
                out.data = data;
                out.reports = out.data["items"].as_array().map_or(0, Vec::len);
                out.extra_why = Some(format!(
                    "I checked your personal SilverBullet memory on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::RememberFact { fact, topic, kind } => {
                if !self.client.can(Scope::Memory) {
                    return Err(Failure::Forbidden);
                }
                let data = crate::server::personal_memory::remember(
                    &self.app.db,
                    fact,
                    topic.as_deref(),
                    kind.as_deref(),
                )
                .await?;
                let state = if matches!(data["state"].as_str(), Some("saved" | "updated")) {
                    "ok"
                } else {
                    "empty"
                };
                let mut out = Observation::empty(state);
                out.data = data;
                out.reports = usize::from(state == "ok");
                out.extra_why = Some(format!(
                    "I updated my dedicated personal memory on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::RecallMemory {
                query,
                topic,
                limit,
            } => {
                if !self.client.can(Scope::Memory) {
                    return Err(Failure::Forbidden);
                }
                let data = crate::server::personal_memory::recall(
                    &self.app.db,
                    query.as_deref(),
                    topic.as_deref(),
                    *limit,
                )
                .await?;
                let empty = data["state"] == "empty";
                let mut out = Observation::empty(if empty { "empty" } else { "ok" });
                out.data = data;
                out.reports = out.data["items"].as_array().map_or(0, Vec::len);
                out.extra_why = Some(format!(
                    "I checked my dedicated personal memory on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::ForgetFact { target } => {
                if !self.client.can(Scope::Memory) {
                    return Err(Failure::Forbidden);
                }
                let data = crate::server::personal_memory::forget(&self.app.db, target).await?;
                let ok = data["state"] == "forgotten";
                let mut out = Observation::empty(if ok { "ok" } else { "empty" });
                out.data = data;
                out.reports = usize::from(ok);
                out.extra_why = Some(format!(
                    "I updated my dedicated personal memory on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::McpCall {
                server,
                tool,
                arguments,
            } => {
                let Some(mcp) = &self.app.mcp_clients else {
                    return Ok(Observation::empty("unavailable"));
                };
                let args: Value =
                    serde_json::from_str(arguments).map_err(|_| Failure::BadInput)?;
                let (data, label) = mcp.call(self.client, server, tool, args).await?;
                let state = if data["state"] == "ok" { "ok" } else { "empty" };
                let mut out = Observation::empty(state);
                out.data = data;
                out.reports = usize::from(state == "ok");
                out.extra_why = Some(format!(
                    "I checked {label} via MCP on {}.",
                    when(self.app, now())
                ));
                return Ok(out);
            }
            Read::WebSearch {
                query,
                category,
                period,
            } => {
                let Some(url) = &self.app.upstream.search_url else {
                    return Ok(Observation::empty("unavailable"));
                };
                let q_words = format!(" {} ", intent::words(query));
                let leaks_host = self.cfg.members().iter().any(|h| {
                    let hk = intent::words(h);
                    hk.len() >= 3 && q_words.contains(&format!(" {hk} "))
                });
                if crate::search::local_only(query) || leaks_host {
                    let mut out = Observation::empty("blocked");
                    out.data = json!({
                        "state": "blocked",
                        "note": "Keep private hosts and personal data out of public web searches. Retry with a standalone public query."
                    });
                    return Ok(out);
                }
                let hits = match crate::search::query_tool(
                    &self.app.upstream.client,
                    url,
                    query,
                    category.as_deref().unwrap_or("general"),
                    period.as_deref().unwrap_or("any"),
                    &self.app.upstream.zone,
                )
                .await
                {
                    Ok(h) => h,
                    Err(Failure::BadInput) => {
                        let mut out = Observation::empty("blocked");
                        out.data = json!({
                            "state": "blocked",
                            "note": "That search query was rejected. Use short, plain public keywords."
                        });
                        return Ok(out);
                    }
                    Err(_) => return Ok(Observation::empty("unavailable")),
                };
                let mut sites = Vec::new();
                let mut items = Vec::new();
                for hit in &hits {
                    if !sites.contains(&hit.source.publisher) && sites.len() < 5 {
                        sites.push(hit.source.publisher.clone());
                    }
                    items.push(json!({
                        "title": hit.source.title,
                        "publisher": hit.source.publisher,
                        "published_at": hit.source.published_at,
                        "snippet": hit.snippet
                    }));
                }
                let mut out = Observation::empty(if items.is_empty() { "empty" } else { "ok" });
                out.data = json!({
                    "state": if items.is_empty() { "empty" } else { "ok" },
                    "source": "Live public web search",
                    "checked_at": when(self.app, now()),
                    "hits": items
                });
                out.reports = items.len();
                let src = if sites.is_empty() {
                    format!("I ran a live public web search on {}.", when(self.app, now()))
                } else {
                    format!(
                        "I ran a live public web search on {} (sources: {}).",
                        when(self.app, now()),
                        sites.join(", ")
                    )
                };
                out.extra_why = Some(src);
                return Ok(out);
            }
            Read::SearchWork {
                target,
                kind,
                query,
            } => {
                return self
                    .history(target.as_deref(), *kind, query.as_deref(), serial)
                    .await;
            }
            _ => {}
        }

        let live = self
            .live
            .get_or_init(|| Live::check(self.app, self.cfg))
            .await;
        if live.checked == 0 {
            let mut result = Observation::empty("unavailable");
            result.coverage(live);
            return Ok(result);
        }
        let (label, scope, waiting, detail) = match call {
            Read::FleetOverview { target, scope } => (
                target.as_deref(),
                *scope,
                *scope == ScopeOfList::Waiting,
                None,
            ),
            Read::InspectAgent { target, detail } => {
                (Some(target.as_str()), ScopeOfList::All, false, Some(*detail))
            }
            _ => unreachable!(),
        };
        let Some(target) = self.target(label) else {
            return Ok(Observation::empty("unknown_reference"));
        };
        let mut rows: Vec<_> = live
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| target.accepts(r))
            .collect();
        let mut waiting_only = waiting;
        let mut lost = false;
        if matches!(scope, ScopeOfList::Previous | ScopeOfList::More) {
            let Some(last) = self.ctx.past.first() else {
                return Ok(Observation::empty("no_prior_list"));
            };
            let order = if scope == ScopeOfList::More {
                waiting_only = last.waiting_only;
                last.remaining.clone()
            } else {
                last.pins.iter().map(|p| p.thread.clone()).collect()
            };
            rows = order
                .iter()
                .filter_map(|id| {
                    rows.iter()
                        .copied()
                        .find(|(_, r)| thread(&r.a) == *id && (!waiting_only || r.waiting()))
                })
                .collect();
            lost = rows.len() < order.len();
        } else if waiting {
            rows.retain(|(_, r)| r.waiting());
        } else if scope == ScopeOfList::Active && matches!(target, Target::Group) {
            rows.retain(|(_, r)| r.waiting() || r.a.state == "working");
        }
        let inspecting = detail.is_some();
        let now_text = when(self.app, now());
        if inspecting && rows.len() != 1 {
            if rows.is_empty() {
                let mut empty = Observation::empty("not_found");
                empty.coverage(live);
                return Ok(empty);
            }
            let mut result = Observation::empty("ambiguous");
            result.coverage(live);
            result.data["total"] = json!(rows.len());
            result.data["subject"] = json!(call.subject());
            result.data["truncated"] = json!(rows.len() > 8);
            for (index, row) in rows.iter().take(8).copied() {
                let a = &row.a;
                let data = json!({
                    "name": display(&a.task),
                    "host": display(&a.host),
                    "project": display(&a.project),
                    "tab": display(&a.tab),
                    "state": a.state,
                    "questions": row.verified.then(|| row.questions.iter().map(|q| q.parts().len()).sum::<usize>()),
                    "evidence": "multiple matching agents; call inspect_agent with the exact id or clarify with the user"
                });
                let why = format!(
                    "I found {} in {} on {} in SIDE2 on {now_text}.",
                    display(&a.task),
                    display(&a.tab),
                    display(&a.host)
                );
                result.add(data, format!("a{}", index + 1), row.pin(), why);
            }
            return Ok(result);
        }
        let mut result = Observation::empty(if rows.is_empty() { "empty" } else { "ok" });
        result.coverage(live);
        result.data["total"] = json!(rows.len());
        result.data["subject"] = json!(call.subject());
        result.data["truncated"] = json!(rows.len() > 20);
        if !inspecting {
            result.data["coverage"]["notes"] = json!(
                "saved_decisions and saved_open count historical records available via search_work. Use inspect_agent on an ID for live statements and full pending questions."
            );
        }
        result.data["changed_since_list"] = json!(lost);
        result.gaps += usize::from(lost);
        if !inspecting {
            result.order = Some((
                rows.iter().map(|(_, r)| thread(&r.a)).collect(),
                waiting_only,
            ));
        }
        let counts = ledger::saved_counts(self.app.work_db(), self.cfg)
            .await
            .unwrap_or_default();
        for (index, row) in rows.iter().take(20).copied() {
            let a = &row.a;
            let mut data = json!({
                "name": display(&a.task),
                "host": display(&a.host),
                "project": display(&a.project),
                "state": a.state,
                "questions": row.verified.then(|| row.questions.iter().map(|q| q.parts().len()).sum::<usize>())
            });
            if let Some(&(decisions, open)) = counts.get(&thread(a)) {
                if decisions > 0 {
                    data["saved_decisions"] = json!(decisions);
                }
                if open > 0 {
                    data["saved_open"] = json!(open);
                }
            }
            if live.rows.iter().any(|other| {
                !std::ptr::eq(other, row)
                    && a.host == other.a.host
                    && a.task.eq_ignore_ascii_case(&other.a.task)
            }) {
                data["tab"] = json!(display(&a.tab));
            }
            let mut why = format!(
                "I checked {} in SIDE2 on {} on {now_text}.",
                display(&a.task),
                display(&a.host)
            );
            if let Some((at, report)) = ledger::current(self.app.work_db(), a).await?
                && digest::eligible(&report)
            {
                data["report"] = json!({"text":report,"first_observed":when(self.app,at),"age_seconds":now().saturating_sub(at)});
                result.reports += 1;
                why.push_str(&format!(" I saw the report on {}.", when(self.app, at)));
            }
            if let Some(want) = detail {
                if matches!(want, InspectDetail::All | InspectDetail::Activity) {
                    match self.excerpts(row).await {
                        Ok(lines) if !lines.is_empty() => {
                            data["recent_agent_statements"] = json!(lines);
                            why.push_str(" I checked the agent's recent statements.");
                            if data.get("report").is_none() {
                                result.reports += 1;
                            }
                        }
                        Ok(_) => data["activity_gap"] = json!("no_shareable_text"),
                        Err(_) => {
                            data["activity_gap"] = json!("live_read_unavailable");
                            result.gaps += 1;
                        }
                    }
                }
                if matches!(
                    want,
                    InspectDetail::All | InspectDetail::Question | InspectDetail::Options
                ) && row.verified
                    && !row.questions.is_empty()
                {
                    let mut qs = Vec::new();
                    for q in row.questions.iter().take(4) {
                        let parts: Vec<String> = q
                            .parts()
                            .into_iter()
                            .take(4)
                            .map(|s| {
                                if s.len() > 600 {
                                    format!("{}...", &s[..s.floor_char_boundary(600)])
                                } else {
                                    s.to_string()
                                }
                            })
                            .collect();
                        let mut qobj = json!({"prompts": parts});
                        if let Some(opts) = q.options() {
                            qobj["options"] = json!(opts);
                        }
                        qs.push(qobj);
                    }
                    data["pending_questions"] = json!(qs);
                    why.push_str(" I checked the pending question in SIDE2.");
                    if data.get("report").is_none() && data.get("recent_agent_statements").is_none()
                    {
                        result.reports += 1;
                    }
                }
            }
            data["evidence"] = if data.get("report").is_some()
                || data.get("recent_agent_statements").is_some()
                || data.get("pending_questions").is_some()
            {
                json!("reported work")
            } else {
                json!("status only, work details unknown")
            };
            result.add(data, format!("a{}", index + 1), row.pin(), why);
        }
        Ok(result)
    }

    async fn excerpts(&self, row: &Row) -> Result<Vec<String>> {
        if !self.cfg.active() || !row.verified || row.a.state == "unknown" {
            return Err(Failure::Unavailable);
        }
        let report = match &self.cfg.reader {
            Some(bridge) => bridge.report(&row.a).await,
            None => self.app.actions.replies.report(&row.a).await,
        }
        .map_err(|_| Failure::Unavailable)?;
        let Some(report) = report else {
            return Ok(Vec::new());
        };
        let key = thread(&row.a);
        let mut out = vec![];
        for line in digest::excerpts(&report).into_iter().rev().take(5) {
            if !ledger::forgotten(self.app.work_db(), &key, &line).await? {
                out.push(line)
            }
        }
        out.reverse();
        Ok(out)
    }

    async fn history(
        &self,
        target: Option<&str>,
        kind: Kind,
        query: Option<&str>,
        serial: usize,
    ) -> Result<Observation> {
        let Some(target) = self.target(target) else {
            return Ok(Observation::empty("unknown_reference"));
        };
        let scoped = !matches!(target, Target::Group);
        let (key, label) = match target {
            Target::Group => (None, ""),
            Target::Label(s) => (None, s),
            Target::Pinned(p) => (Some(p.thread.as_str()), ""),
        };
        let kind = match kind {
            Kind::All => "history",
            Kind::Progress => "progress",
            Kind::Decision => "decision",
            Kind::Open => "open",
        };
        let page = ledger::search_history(
            self.app.work_db(),
            self.cfg,
            ledger::SearchFilter {
                key,
                kind,
                target: label,
                query,
                scoped,
            },
        )
        .await?;
        let mut out = Observation::empty("empty");
        out.data["total"] = json!(page.total);
        out.data["truncated"] = json!(page.truncated);
        out.data["coverage"] = json!({
            "source":"saved observations only",
            "scope":if scoped {"selected subject"} else {"fleet"},
            "kind":kind,
            "query_filtered": query.is_some(),
            "complete": !page.truncated,
            "live_work":"For live work across agents, also check fleet_overview or inspect_agent."
        });
        for (i, r) in page.rows.iter().enumerate() {
            let field = |k: &str| r[k].as_str().unwrap_or("");
            if !digest::eligible(field("text")) {
                continue;
            }
            out.state = "ok";
            out.data["state"] = json!("ok");
            let at = when(
                self.app,
                r["observed_at"].as_i64().ok_or(Failure::Database)?,
            );
            let why = format!(
                "I saved the SIDE2 {} report from {} on {} on {at}.",
                field("kind"),
                display(field("name")),
                display(field("host"))
            );
            let item = json!({
                "name": display(field("name")),
                "host": display(field("host")),
                "project": display(field("project")),
                "kind": field("kind"),
                "text": field("text"),
                "first_observed": at,
                "historical": true
            });
            out.add(
                item,
                format!("h{serial}_{}", i + 1),
                Pin {
                    thread: field("thread").into(),
                    host: field("host").into(),
                    name: field("name").into(),
                    project: field("project").into(),
                    tab: field("tab").into(),
                    prompts: vec![],
                    round: None,
                },
                why,
            );
            out.reports += 1;
        }
        Ok(out)
    }

    pub fn related(&self, call: &Read, result: &mut Observation) {
        if !matches!(call, Read::InspectAgent { .. } | Read::SearchWork { .. })
            || !matches!(result.state, "ok" | "empty")
        {
            return;
        }
        let Some(focus) = self.ctx.past.first().and_then(Frame::focused) else {
            return;
        };
        if !matches!(self.target(call.target()), Some(Target::Pinned(pin)) if pin.thread == focus.thread)
        {
            return;
        }
        let mut seen = HashSet::from([&focus.thread]);
        let mut other = vec![];
        for pin in self.ctx.past.iter().flat_map(|frame| &frame.pins) {
            if seen.insert(&pin.thread) {
                let handle = format!("r{}", other.len() + 1);
                other.push(json!({"target":handle,"name":display(&pin.name)}));
                if !self.references.contains_key(&handle) {
                    result.references.push((handle, pin.clone()));
                }
                if other.len() == 6 {
                    break;
                }
            }
        }
        if !other.is_empty() {
            result.data["other_recent_subjects"] = json!({
                "scope":"Other recently discussed agents you can inspect in parallel if relevant.",
                "targets":other
            });
        }
    }

    pub fn record(&mut self, call: &Read, observation: Observation) {
        if observation.count() == 0 && observation.reports == 0 {
            self.no_result = Some(match (observation.state, call) {
                ("ambiguous", _) => "I found several matches. Which agent or host did you mean?",
                ("no_prior_list" | "unknown_reference", _) => {
                    "Which project or agent should I check?"
                }
                (
                    "empty",
                    Read::FleetOverview {
                        scope: ScopeOfList::Waiting,
                        ..
                    },
                ) => "I didn't find any blocked agents or open questions in the sessions I checked.",
                (
                    "empty",
                    Read::FleetOverview {
                        scope: ScopeOfList::More,
                        ..
                    },
                ) => "That's everyone I could verify from that list.",
                (
                    "empty",
                    Read::SearchWork {
                        kind: Kind::Decision,
                        ..
                    },
                ) => "I couldn't find a recorded decision for that.",
                (
                    "empty",
                    Read::SearchWork {
                        kind: Kind::Open, ..
                    },
                ) => "I didn't find any saved open issues for that.",
                ("empty", Read::SearchWork { .. }) => "I didn't find a saved report for that.",
                _ => "I didn't find a matching result in the sources I checked.",
            });
        }
        if let Some(why) = observation.extra_why
            && !self.extra_evidence.contains(&why)
        {
            self.extra_evidence.push(why);
        }
        self.references.extend(observation.references);
        if let Some(order) = observation.order
            && (self.order.is_none() || !order.1)
        {
            self.order = Some(order);
        }
        self.gap |= observation.gaps > 0
            || matches!(observation.state, "unavailable" | "timed_out" | "too_large");
        for (id, support) in observation.support {
            self.support.insert(id, support);
        }
    }

    /// Build focus pins, provenance, and coverage notes automatically from the
    /// verified sources actually read during this turn.
    pub fn finish_auto(&self, mut text: String) -> Response {
        let mut frame = Frame::default();
        let mut evidence = self.extra_evidence.clone();
        let spoken = format!(" {} ", intent::words(&text));

        // Prefer subjects explicitly mentioned by name in the spoken answer,
        // ordered by their spoken appearance so ordinal follow-ups ("the second one")
        // match what the user heard.
        let mut mentioned: Vec<(usize, &Support)> = Vec::new();
        for entry in self.support.values() {
            let name_key = intent::words(&entry.pin.name);
            if !name_key.is_empty()
                && let Some(pos) = spoken.find(&format!(" {name_key} "))
            {
                mentioned.push((pos, entry));
            }
        }
        mentioned.sort_by_key(|(pos, _)| *pos);

        let chosen: Vec<&Support> = if !mentioned.is_empty() {
            mentioned.into_iter().map(|(_, e)| e).collect()
        } else {
            self.support.values().take(8).collect()
        };

        for entry in chosen {
            if let Some(kind) = entry.kind {
                frame.report_kind = Some(match frame.report_kind {
                    Some(other) if other != kind => Kind::All,
                    _ => kind,
                });
            }
            if !evidence.contains(&entry.why) {
                evidence.push(entry.why.clone());
            }
            if let Some(saved) = frame
                .pins
                .iter_mut()
                .find(|p| p.thread == entry.pin.thread)
            {
                if saved.round.is_none() && entry.pin.round.is_some() {
                    *saved = entry.pin.clone();
                }
            } else if frame.pins.len() < 8 {
                frame.pins.push(entry.pin.clone());
            }
        }

        if let Some((order, waiting)) = &self.order {
            frame.remaining = order
                .iter()
                .filter(|key| !frame.pins.iter().any(|p| &p.thread == *key))
                .cloned()
                .collect();
            frame.waiting_only = *waiting;
        }
        if let Some(live) = self.live.get() {
            let note = live.coverage();
            if !note.is_empty() {
                // Only append the coverage suffix if the model didn't already name the gap.
                let mentioned_missing = live
                    .missing
                    .iter()
                    .all(|h| spoken.contains(&format!(" {} ", intent::words(h))));
                let mentioned_partial = live
                    .partial
                    .iter()
                    .all(|h| spoken.contains(&format!(" {} ", intent::words(h))));
                if !mentioned_missing || !mentioned_partial {
                    text.push_str(&note);
                }
            }
            if evidence.is_empty() {
                evidence.push(format!("I checked SIDE2 on {}.", when(self.app, now())));
            }
            if !note.is_empty() {
                evidence.push(note);
            }
        }
        frame.evidence = evidence.join(" ");
        Response::summary(text, frame)
    }
}
