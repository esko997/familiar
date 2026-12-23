//! The only bridge from private SIDE2 reads to the conversational harness.
//! Real session identities, question keys and raw transcripts never cross it.
//! IDs such as a2 are local to *one* turn. p2 means the second spoken subject
//! of the prior turn, even when the roster has subsequently been reordered.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
use tokio::sync::OnceCell;

use super::requests::{DetailOfQuestion, ScopeOfList};
pub(in crate::server) use super::requests::{Exact, Kind, Read};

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
    cfg: &'a Workspace,
    text: &'a str,
    ctx: Context,
    live: OnceCell<Live>,
    support: BTreeMap<String, Support>,
    references: BTreeMap<String, Pin>,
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
    pub async fn open(app: &'a App, cfg: &'a Workspace, ask: &'a Ask) -> Result<Self> {
        Ok(Self {
            app,
            cfg,
            text: &ask.text,
            ctx: Context::load(app, cfg, ask.conversation_id.as_deref(), None).await?,
            live: OnceCell::new(),
            support: BTreeMap::new(),
            references: BTreeMap::new(),
            order: None,
            gap: false,
            no_result: None,
            default_target: None,
        })
    }

    // A spoken list can mention several agents but only one pending
    // question. Preserve that exact pin even if another prompt arrives.
    fn question_position(&self) -> Option<usize> {
        let last = self.ctx.past.first()?;
        if let Some(selected) = last.selected {
            return (!last.pins.get(selected)?.prompts.is_empty()).then_some(selected);
        }
        let mut pending = last
            .pins
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.prompts.is_empty());
        let (i, _) = pending.next()?;
        pending.next().is_none().then_some(i)
    }

    pub fn prior_question(&self) -> bool {
        self.question_position().is_some()
    }

    pub fn active_work(&self) -> bool {
        self.ctx.active
    }

    pub fn hint(&self, private: bool) -> String {
        // The caller already supplied these labels. Surface them as candidates
        // alongside prior pointers, never as a command or an inferred intent.
        let labels: Vec<String> = self
            .ctx
            .subjects(self.app, self.cfg, self.text)
            .into_iter()
            .filter(|s| display(s) == s)
            .collect();
        let mention = match labels.as_slice() {
            [] => String::new(),
            [only] => format!(
                " The current message mentions the known label {}. Use that label when it names the subject.",
                json!(only)
            ),
            many => format!(
                " The current message mentions the known labels {}. Use those labels when targeting those subjects.",
                many.iter()
                    .map(|s| json!(s).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let Some(last) = self.ctx.past.first() else {
            return format!("No recent work answer.{mention}");
        };
        let position = if self.ctx.active {
            "The preceding turn was"
        } else {
            "An earlier work conversation was"
        };
        let subject = if last.asking {
            "an agent question"
        } else if last.waiting_only {
            "agents needing input"
        } else {
            match last.report_kind {
                Some(Kind::Decision) => "a recorded decision",
                Some(Kind::Progress) => "a progress report",
                Some(Kind::Open) => "a recorded open issue in the work history",
                _ => "agent work",
            }
        };
        let focus = match last.selected {
            Some(i) => format!("The previous focus was the subject at position {}", i + 1),
            None if last.pins.len() == 1 => {
                "That exchange concerned one specific agent. Use target focus for a follow-up about that agent. A new topic can concern an earlier agent".into()
            }
            None => format!("There were {} subjects in spoken order", last.pins.len()),
        };
        let more = if last.remaining.is_empty() {
            ""
        } else {
            " More subjects are available."
        };
        let mut hint = format!("{position} about {subject}. {focus}.{more}");
        if !private {
            if let Some(index) = self.question_position() {
                let pointer = if last.focused().is_some() {
                    "focus".into()
                } else {
                    format!("p{}", index + 1)
                };
                hint.push_str(&format!(" An open question was observed for {pointer}. For its content use read_question directly with target {pointer}. Only that tool can give the actual question or choices."));
            }
            hint.push_str(" Attribution is available via work_source.");
        }
        hint.push_str(&mention);
        hint
    }

    fn target<'b>(&'b self, target: Option<&'b str>) -> Option<Target<'b>> {
        let Some(s) = target else {
            return Some(Target::Group);
        };
        let s = s.trim();
        if s == "fleet" {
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
        // A model may narrow the roster by a label the user actually said.
        // Guessed handles and synthetic session IDs are never resolved.
        let key = intent::words(s);
        if key.is_empty()
            || key.len() > 128
            || !format!(" {} ", intent::words(self.text)).contains(&format!(" {key} "))
        {
            return None;
        }
        Some(Target::Label(s))
    }

    // Scope is a property of the requested read, independent of phrasing.
    // A history lookup defaults to its selected subject. An explicit fleet
    // query always works. Never silently widen a focused lookup in a later hop.
    pub fn bind(&self, call: &mut Read) {
        let (history, has_query) = match call {
            Read::SearchWorkHistory { query, .. } => (true, query.is_some()),
            _ => (false, false),
        };
        let target = match call {
            // An explicit all-agents request can broaden a focused history lookup.
            Read::ListAgents {
                scope: ScopeOfList::All,
                target: None,
            } => return,
            Read::ListAgents {
                scope: ScopeOfList::More | ScopeOfList::Previous,
                ..
            }
            | Read::Activity { .. } => return,
            Read::SearchWorkHistory { target, .. }
            | Read::ListWaitingAgents { target }
            | Read::ListAgents { target, .. } => target,
        };
        if let Some(value) = target {
            *target = Some(value.trim().to_owned());
        } else if has_query {
            // A topic keyword search with no explicit target searches the whole fleet.
            return;
        } else if let Some(bound) = &self.default_target {
            *target = Some(bound.clone());
        } else if history
            && self.ctx.active
            && self.ctx.past.first().and_then(Frame::focused).is_some()
        {
            *target = Some("focus".into());
        }
        // "fleet" and an unscoped group are the same effective request.
        if target.as_deref() == Some("fleet") {
            *target = None;
        }
    }

    pub fn set_scope(&mut self, first: Option<&Read>) {
        self.default_target = Some(first.and_then(Read::target).unwrap_or("fleet").to_owned());
    }

    pub async fn read(&self, call: &Read, serial: usize) -> Result<Observation> {
        if !self.cfg.active() {
            return Err(Failure::Forbidden);
        }
        if let Read::SearchWorkHistory {
            target,
            kind,
            query,
        } = call
        {
            return self
                .history(target.as_deref(), *kind, query.as_deref(), serial)
                .await;
        }
        // Parallel probes share one authorized snapshot. No background task
        // survives cancellation. New turns always check discovery again.
        let live = self
            .live
            .get_or_init(|| Live::check(self.app, self.cfg))
            .await;
        if live.checked == 0 {
            let mut result = Observation::empty("unavailable");
            result.coverage(live);
            return Ok(result);
        }
        let (label, scope, waiting) = match call {
            Read::ListAgents { target, scope } => (target.as_deref(), *scope, false),
            Read::ListWaitingAgents { target } => (target.as_deref(), ScopeOfList::All, true),
            Read::Activity { target } => (Some(target.as_str()), ScopeOfList::All, false),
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
        let activity = matches!(call, Read::Activity { .. });
        let now_text = when(self.app, now());
        if activity && rows.len() != 1 {
            if rows.is_empty() {
                let mut empty = Observation::empty("not_found");
                empty.coverage(live);
                return Ok(empty);
            }
            // Return bounded disambiguating candidates so the model can either
            // batch-read exact IDs immediately or ask the user which session they meant.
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
                    "evidence": "ambiguous match; call read_agent_activity with this exact id or clarify with the user"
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
        result.data["truncated"] = json!(rows.len() > 16);
        if !activity {
            result.data["coverage"]["reports"] = json!(
                "Only saved current-round progress is inline. saved_decisions and saved_open count recorded history available via search_work_history. Use read_agent_activity for missing live detail."
            );
        }
        result.data["changed_since_list"] = json!(lost);
        result.gaps += usize::from(lost);
        if !activity {
            result.order = Some((
                rows.iter().map(|(_, r)| thread(&r.a)).collect(),
                waiting_only,
            ));
        }
        let counts = ledger::saved_counts(self.app.work_db(), self.cfg)
            .await
            .unwrap_or_default();
        for (index, row) in rows.iter().take(16).copied() {
            let a = &row.a;
            let mut data = json!({
                "name": display(&a.task), "host":display(&a.host), "project":display(&a.project),
                "state":a.state, "questions":row.verified.then(||row.questions.iter().map(|q|q.parts().len()).sum::<usize>())
            });
            if let Some(&(decisions, open)) = counts.get(&thread(a)) {
                if decisions > 0 {
                    data["saved_decisions"] = json!(decisions);
                }
                if open > 0 {
                    data["saved_open"] = json!(open);
                }
            }
            // A tab title is a location and may have no connection to the
            // task. Only disclose it to distinguish otherwise identical names.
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
            if activity {
                match self.excerpts(row).await {
                    Ok(lines) if !lines.is_empty() => {
                        data["recent_agent_statements"] = json!(lines);
                        why.push_str(" I checked the agent's recent report.");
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
            data["evidence"] =
                if data.get("report").is_some() || data.get("recent_agent_statements").is_some() {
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
        for line in digest::excerpts(&report).into_iter().rev().take(3) {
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
            "limit": match (scoped, kind, query.is_some()) {
                (true, "history", false) => "up to two per category",
                (false, "history", false) => "up to four per category",
                (true, "history", true) => "up to eight matches",
                (true, "progress", _) => "up to three recent",
                (true, _, _) => "up to six",
                (false, _, _) => "up to twelve across fleet",
            },
            "complete": !page.truncated,
            "live_work":"For a topic across subjects, check list_agents with target fleet and read_agent_activity before concluding no one is working on it."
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

    // A topic can refer to an earlier agent rather than the last one.
    // Reuse existing private pointers only. A prior name is a lead for
    // another read, never a source for a new claim.
    pub fn related(&self, call: &Read, result: &mut Observation) {
        if !matches!(
            call,
            Read::Activity { .. } | Read::SearchWorkHistory { .. }
        ) || !matches!(result.state, "ok" | "empty")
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
                "scope":"These previously mentioned agents are outside this result. For a topic missing here check their live activity in parallel. Only cite verified results.",
                "targets":other
            });
        }
    }

    pub fn source_ids(&self) -> Vec<&str> {
        self.support.keys().map(String::as_str).collect()
    }

    pub fn record(&mut self, call: &Read, observation: Observation) {
        if observation.count() == 0 {
            self.no_result = Some(match (observation.state, call) {
                ("ambiguous", _) => "I found several matches. Which agent or host did you mean?",
                ("no_prior_list" | "unknown_reference", _) => {
                    "Which project or agent should I check?"
                }
                ("empty", Read::ListWaitingAgents { .. }) => {
                    "I didn't find any blocked agents or open questions in the sessions I checked."
                }
                (
                    "empty",
                    Read::ListAgents {
                        scope: ScopeOfList::More,
                        ..
                    },
                ) => "That's everyone I could verify from that list.",
                (
                    "empty",
                    Read::SearchWorkHistory {
                        kind: Kind::Decision,
                        ..
                    },
                ) => "I couldn't find a recorded decision for that.",
                (
                    "empty",
                    Read::SearchWorkHistory {
                        kind: Kind::Open, ..
                    },
                ) => "I didn't find any saved open issues for that.",
                ("empty", Read::SearchWorkHistory { .. }) => {
                    "I didn't find a saved report for that."
                }
                _ => "I didn't find a matching agent in the sessions I checked.",
            });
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

    // Only a verified absence may return to the model. Ambiguity, changed
    // prompts and the actual question always end with a server response.
    pub async fn exact(&mut self, call: Exact) -> Result<Option<Response>> {
        if !self.cfg.active() {
            return Err(Failure::Forbidden);
        }
        let mut frame = self.ctx.past.first().cloned().unwrap_or_default();
        let Exact::ReadQuestion { target, detail } = call else {
            if frame.evidence.is_empty() {
                return Ok(Some(Response::plain(
                    "I don't have a work source for that yet.",
                )));
            }
            return Ok(Some(Response::work(frame.evidence.clone(), frame)));
        };
        // Revalidate after the last model hop. A changed prompt/round or a
        // replacement in the same tab must never silently become the subject.
        let live = self
            .live
            .get_or_init(|| Live::check(self.app, self.cfg))
            .await;
        let prior =
            matches!(target.as_deref(), Some("focus")) || (target.is_none() && self.ctx.active);
        let pending = prior
            .then(|| self.question_position())
            .flatten()
            .and_then(|i| self.ctx.past.first()?.pins.get(i))
            .map(Target::Pinned);
        match pending.or_else(|| self.target(target.as_deref())) {
            Some(Target::Pinned(p)) => {
                if let Some(index) = frame.pins.iter().position(|q| q.thread == p.thread) {
                    frame.selected = Some(index);
                } else {
                    frame = Frame {
                        pins: vec![p.clone()],
                        ..Frame::default()
                    };
                }
            }
            Some(Target::Label(s)) => {
                if let Some(old) = self.ctx.find(s) {
                    frame = old;
                } else {
                    frame = Frame {
                        pins: live
                            .rows
                            .iter()
                            .filter(|r| r.matches(s))
                            .map(Row::pin)
                            .collect(),
                        ..Frame::default()
                    };
                }
            }
            Some(Target::Group) => {
                if frame.pins.is_empty() || !self.ctx.active {
                    frame = Frame {
                        pins: live
                            .rows
                            .iter()
                            .filter(|r| r.waiting())
                            .map(Row::pin)
                            .collect(),
                        ..Frame::default()
                    };
                }
            }
            None => {
                return Ok(Some(Response::plain(
                    "Which agent's question should I check?",
                )));
            }
        }
        if let Some(pin) = frame.focused()
            && pin.prompts.is_empty()
            && let Some(row) = live.rows.iter().find(|r| thread(&r.a) == pin.thread)
            && row.verified
            && row.questions.is_empty()
            && pin
                .round
                .as_ref()
                .is_none_or(|prior| *prior == round(&row.a))
        {
            self.default_target = target;
            self.no_result = Some("I couldn't find an open question for that agent.");
            return Ok(None);
        }
        follow(
            self.app,
            live,
            frame,
            match detail {
                DetailOfQuestion::Question => Detail::Question,
                DetailOfQuestion::Options => Detail::Options,
            },
        )
        .await
        .map(Some)
    }

    pub fn finish(&self, mut text: String, ids: Vec<String>) -> Option<Response> {
        if !self.cfg.active() {
            return None;
        }
        let mut frame = Frame::default();
        let mut evidence = vec![];
        for id in ids {
            let entry = self.support.get(&id)?;
            if let Some(kind) = entry.kind {
                frame.report_kind = Some(match frame.report_kind {
                    Some(other) if other != kind => Kind::All,
                    _ => kind,
                });
            }
            if !evidence.contains(&entry.why) {
                evidence.push(entry.why.clone());
            }
            if let Some(saved) = frame.pins.iter_mut().find(|p| p.thread == entry.pin.thread) {
                // A historical report has no live prompt key. Preserve the
                // verified pin even if the model cited the history first.
                if saved.round.is_none() && entry.pin.round.is_some() {
                    *saved = entry.pin.clone();
                }
            } else {
                frame.pins.push(entry.pin.clone());
            }
        }
        // If every cited subject is named explicitly and unambiguously,
        // the words actually spoken are authoritative for ordinal follow-ups.
        let spoken = format!(" {} ", intent::words(&text));
        let position = |p: &Pin| spoken.find(&format!(" {} ", intent::words(&p.name)));
        let positions: HashSet<_> = frame.pins.iter().filter_map(position).collect();
        if positions.len() == frame.pins.len() {
            frame.pins.sort_by_key(position);
        }
        if frame.pins.is_empty() {
            if !self.support.is_empty() {
                return None;
            }
            // With no evidence, do not let the model make a positive or
            // negative claim about people it could not verify.
            text = if self.gap {
                "I couldn't verify enough information to answer that.".into()
            } else {
                self.no_result
                    .unwrap_or("I couldn't verify a matching result.")
                    .into()
            };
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
            if live.checked == 0 && self.support.is_empty() {
                return Some(Response::plain("I couldn't verify SIDE2 right now."));
            }
            let note = live.coverage();
            if !note.is_empty() {
                text.push_str(&note);
            }
            if evidence.is_empty() {
                evidence.push(format!("I checked SIDE2 on {}.", when(self.app, now())));
            }
            if !note.is_empty() {
                evidence.push(note);
            }
        }
        if self.gap
            && !self.support.is_empty()
            && self.live.get().is_none_or(|l| l.coverage().is_empty())
        {
            text.push_str(" I couldn't verify all the requested information.");
        }
        frame.evidence = evidence.join(" ");
        Some(Response::summary(text, frame))
    }
}
