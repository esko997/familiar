//! Answer agent questions locally from identity-bound observations or the aggregate feed.
mod intent;
use crate::server::{Failure, Result};
use intent::{Kind, Question, words};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::RwLock,
    time::{Duration, Instant},
};

/// The displayed status and the pointer for "what did it say?" must
/// come from the same observations. Never reparse the user's question.
pub struct Status {
    pub text: String,
    pub focus: Option<crate::observer::Identity>,
}

impl Status {
    fn plain(text: String) -> Self {
        Self { text, focus: None }
    }

    pub fn session(a: &crate::observer::Agent) -> Self {
        let state = match a.state.as_str() {
            "unknown" => "has no reported state".to_string(),
            "exited" => "has exited".into(),
            other => format!("is {other}"),
        };
        Self {
            text: format!(
                "{} {state} on {}, in {} under {}.",
                a.task, a.host, a.tab, a.project
            ),
            focus: Some(a.identity.clone()),
        }
    }
}

// Normalize each label separately, so a number cannot attach to the
// previous field (for example a project preceding a numeric tab).
fn labels(fields: &[&str]) -> Vec<String> {
    fields
        .iter()
        .flat_map(|f| intent::Utterance::new(f).terms())
        .collect()
}

const WINDOW: Duration = Duration::from_secs(30 * 60);
const TTL: Duration = Duration::from_secs(30);
/// Match an entire spoken shell name and optional location. Do not choose
/// between identical labels or treat adjacent words as a fuzzy name.
fn matching<'a>(
    s: &'a crate::observer::Snapshot,
    terms: &[String],
) -> Vec<&'a crate::observer::Agent> {
    if terms.is_empty() {
        return vec![];
    }
    s.agents
        .iter()
        .filter(|a| {
            let task = intent::Utterance::new(&a.task).terms();
            let context = labels(&[&a.host, &a.project, &a.tab, &a.task]);
            !task.is_empty()
                && task.iter().all(|t| terms.contains(t))
                && terms.iter().all(|t| context.contains(t))
        })
        .collect()
}

fn named_question(s: &crate::observer::Snapshot, q: &Question) -> Option<Status> {
    if q.others || !matches!(q.kind, Kind::Summary | Kind::Details) {
        return None;
    }
    let matches = matching(s, &q.terms);
    match matches.as_slice() {
        [] => None,
        [a] => {
            let mut status = Status::session(a);
            if q.kind == Kind::Details {
                status.text.push_str(" I can see status and labels only.");
            }
            Some(status)
        }
        many => Some(Status::plain(format!(
            "I found {} matching agents. Please include the host, project, or tab.",
            many.len()
        ))),
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum State {
    Unknown,
    Idle,
    Working,
    Blocked,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Agent {
    host: String,
    project: String,
    task: String,
    state: State,
    needs_input: bool,
    #[serde(skip)]
    last_working: Option<Instant>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    hosts: Vec<String>,
    offline: u16,
    agents: Vec<Agent>,
    #[serde(skip)]
    since: Option<Instant>,
}

fn label(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.trim() == s
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ._+-()".contains(c))
}

#[derive(Default)]
pub struct Feed(RwLock<Option<(Instant, Snapshot)>>);

impl Feed {
    pub fn publish(&self, mut data: Snapshot) -> Result<()> {
        if data.hosts.is_empty()
            || data.hosts.len() > 64
            || data.agents.len() > 256
            || data
                .hosts
                .iter()
                .enumerate()
                .any(|(i, h)| !label(h) || data.hosts[..i].contains(h))
            || data
                .agents
                .iter()
                .any(|a| !data.hosts.contains(&a.host) || !label(&a.project) || !label(&a.task))
        {
            return Err(Failure::BadInput);
        }
        let mut guard = self.0.write().unwrap();
        let now = Instant::now();
        let previous = guard
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at) < TTL)
            .map(|(_, s)| s);
        data.observe(previous, now);
        *guard = Some((now, data));
        Ok(())
    }
    fn read<T>(&self, f: impl FnOnce(Option<(&Snapshot, u64)>) -> T) -> T {
        let guard = self.0.read().unwrap();
        f(guard.as_ref().and_then(|(at, data)| {
            let age = at.elapsed();
            (age < TTL).then_some((data, age.as_secs()))
        }))
    }
    pub fn attention(&self) -> Option<usize> {
        self.read(|view| view.map(|(s, _)| s.agents.iter().filter(|a| a.needs_input).count()))
    }
    pub fn view(&self) -> Value {
        self.read(|view| match view {
            None => json!({"fresh":false,"briefing":UNAVAILABLE}),
            Some((s, age)) => {
                json!({"fresh":true,"age_seconds":age,"hosts":s.hosts,"offline":s.offline,
                "agents":s.agents,"recent":s.recent(Instant::now()),"briefing":s.summary(&Question::default())})
            }
        })
    }
    /// An unqualified fleet filter or a complete, unique label needs no
    /// inference. Leave partial labels and unclear references for the model.
    pub fn quick_answer(
        &self,
        sessions: Option<&crate::observer::Snapshot>,
        text: &str,
        prior: &[&str],
    ) -> Option<Status> {
        let q = Question::parse(text, prior)?;
        if q.others {
            return None;
        }
        let fleet = prior.is_empty()
            && q.terms.is_empty()
            && matches!(
                q.kind,
                Kind::Working
                    | Kind::Idle
                    | Kind::Blocked
                    | Kind::Attention
                    | Kind::Projects
                    | Kind::Hosts
                    | Kind::Recent
            );
        if !fleet {
            if q.kind != Kind::Summary || q.terms.is_empty() {
                return None;
            }
            if let Some(snapshot) = sessions {
                return named_question(snapshot, &q);
            }
        }
        self.read(|fresh| {
            let (s, _) = fresh?;
            if !fleet {
                let (matches, partial) = s.match_agents(&q.terms);
                if partial
                    || matches.len() != 1
                    || intent::Utterance::new(&matches[0].task).terms() != q.terms
                {
                    return None;
                }
            }
            Some(Status::plain(s.summary(&q)))
        })
    }

    /// Model-selected filters are applied to fresh local observations only.
    /// A label is data, never reparsed as another request.
    pub fn filtered(
        &self,
        sessions: Option<&crate::observer::Snapshot>,
        filter: &str,
        target: &str,
    ) -> Result<Status> {
        let kind = match filter {
            "summary" | "" => Kind::Summary,
            "working" => Kind::Working,
            "idle" => Kind::Idle,
            "blocked" => Kind::Blocked,
            "attention" => Kind::Attention,
            "recent" => Kind::Recent,
            "projects" => Kind::Projects,
            "hosts" => Kind::Hosts,
            _ => return Err(Failure::Upstream),
        };
        let terms = intent::Utterance::new(target).terms();
        if !target.is_empty() && !target.eq_ignore_ascii_case("all") && terms.is_empty() {
            return Ok(Status::plain("Which agent or project did you mean?".into()));
        }
        let q = Question {
            kind,
            terms,
            others: false,
        };
        Ok(self.status(sessions, &q))
    }

    fn status(&self, sessions: Option<&crate::observer::Snapshot>, q: &Question) -> Status {
        if let Some(answer) = sessions.and_then(|s| named_question(s, q)) {
            return answer;
        }
        self.read(|view| {
            let Some((feed, _)) = view else {
                return Status::plain(UNAVAILABLE.into());
            };
            // The aggregate feed has no session IDs. Only bind a unique
            // complete label match, verified against the live observer.
            let mut status = Status::plain(feed.summary(q));
            if q.kind == Kind::Summary
                && !q.others
                && !q.terms.is_empty()
                && let Some(s) = sessions
                && let (matches, false) = feed.match_agents(&q.terms)
                && let [only] = matches.as_slice()
                && let [live] = group_targets_by_terms(s, &q.terms, false).as_slice()
                && only.key()
                    == (
                        live.host.as_str(),
                        live.project.as_str(),
                        live.task.as_str(),
                    )
            {
                status.focus = Some(live.identity.clone());
            }
            status
        })
    }

    pub fn local_status(
        &self,
        sessions: Option<&crate::observer::Snapshot>,
        text: &str,
        prior: &[&str],
        allowed: bool,
    ) -> Option<Status> {
        let q = Question::parse(text, prior)?;
        if !allowed {
            return Some(Status::plain(
                "This device doesn't have access to agent status.".into(),
            ));
        }
        if q.kind == Kind::Control {
            return Some(Status::plain(
                "I can't perform that Side2 action as requested. Nothing was sent.".into(),
            ));
        }
        Some(self.status(sessions, &q))
    }

    #[cfg(test)]
    fn answer(&self, text: &str, prior: &[&str], allowed: bool) -> Option<String> {
        self.local_status(None, text, prior, allowed)
            .map(|answer| answer.text)
    }
}
const UNAVAILABLE: &str = "I don't have a current Side2 update. Please try again shortly.";

impl Agent {
    fn key(&self) -> (&str, &str, &str) {
        (&self.host, &self.project, &self.task)
    }
    fn working(&self) -> bool {
        self.state == State::Working && !self.needs_input
    }
    fn name(&self) -> String {
        if self.task == self.project {
            self.task.clone()
        } else {
            format!("{} in {}", self.task, self.project)
        }
    }
    fn status(&self) -> &'static str {
        if self.needs_input {
            return "needs your input";
        }
        match self.state {
            State::Idle => "is idle",
            State::Working => "is working",
            State::Blocked => "is blocked",
            State::Unknown => "has no reported state",
        }
    }
    fn recent(&self, now: Instant) -> Option<Duration> {
        self.last_working
            .map(|t| now.saturating_duration_since(t))
            .filter(|age| *age < WINDOW)
    }
}

impl Snapshot {
    // There are no session IDs in this feed. Never transfer observations
    // between ambiguous labels, missing panes or disconnected peers.
    fn observe(&mut self, previous: Option<&Self>, now: Instant) {
        self.since = Some(previous.and_then(|s| s.since).unwrap_or(now));
        let mut seen = std::collections::HashMap::new();
        for a in previous.into_iter().flat_map(|s| &s.agents) {
            seen.entry(a.key())
                .and_modify(|v| *v = None)
                .or_insert(a.last_working);
        }
        let mut unique = std::collections::HashSet::new();
        for a in &self.agents {
            if !unique.insert(a.key()) {
                seen.remove(&a.key());
            }
        }
        let observed: Vec<_> = self
            .agents
            .iter()
            .map(|a| {
                if a.working() {
                    Some(now)
                } else {
                    seen.get(&a.key())
                        .copied()
                        .flatten()
                        .filter(|t| now.saturating_duration_since(*t) < WINDOW)
                }
            })
            .collect();
        for (agent, last_working) in self.agents.iter_mut().zip(observed) {
            agent.last_working = last_working;
        }
    }
    fn coverage(&self, now: Instant) -> Duration {
        self.since.map_or(Duration::ZERO, |t| {
            now.saturating_duration_since(t).min(WINDOW)
        })
    }
    fn recent(&self, now: Instant) -> Value {
        let agents = self
            .agents
            .iter()
            .filter_map(|a| {
                a.recent(now).map(|age|json!({
            "host":a.host,"project":a.project,"task":a.task,"last_working_seconds_ago":age.as_secs()
        }))
            })
            .collect::<Vec<_>>();
        json!({"window_seconds":WINDOW.as_secs(),"observed_seconds":self.coverage(now).as_secs(),"agents":agents})
    }
    fn match_agents(&self, terms: &[String]) -> (Vec<&Agent>, bool) {
        if terms.is_empty() {
            return (self.agents.iter().collect(), false);
        }
        let mut best = 0;
        let mut matches = Vec::new();
        let mut possible = Vec::new();
        for a in &self.agents {
            let labels = labels(&[&a.project, &a.task, &a.host]);
            let matches_word = |word: &str| {
                labels
                    .iter()
                    .any(|l| l == word || l.trim_end_matches(|c: char| c.is_ascii_digit()) == word)
            };
            let score = terms.iter().filter(|t| matches_word(t)).count();
            // A shared role like "dev" alone does not identify a project.
            // Speech recognition sometimes combines two abbreviations.
            // Never use these shorter suffixes as exact matches.
            if score < terms.len()
                && !terms
                    .iter()
                    .any(|t| !matches!(t.as_str(), "dev" | "development") && matches_word(t))
            {
                let short_name = words(&a.task);
                if short_name.first().is_some_and(|prefix| {
                    prefix.len() >= 3
                        && prefix.bytes().all(|b| b.is_ascii_alphabetic())
                        && terms.iter().any(|t| {
                            (1..=2).contains(&t.len().saturating_sub(prefix.len()))
                                && t.ends_with(prefix)
                        })
                }) {
                    possible.push(a);
                }
                continue;
            }
            if score > best {
                best = score;
                matches.clear();
            }
            if score == best {
                matches.push(a);
            }
        }
        if matches.is_empty() && possible.len() <= 3 {
            return (possible, true);
        }
        if best == 1 && terms.len() > 1 && matches.len() > 3 {
            matches.clear();
        }
        (matches, best < terms.len())
    }
    fn summary(&self, q: &Question) -> String {
        let mut out = self.response(q, Instant::now());
        match self.offline {
            0 => {}
            1 => out.push_str(" One peer is offline."),
            n => out.push_str(&format!(" {n} peers are offline.")),
        }
        out
    }
    fn response(&self, q: &Question, now: Instant) -> String {
        use Kind::*;
        if q.kind == Capabilities {
            return format!(
                "I can see {} Side2 agents on {} connected hosts, their project and tab names, current states, input requests, and recent work I've observed. I can't read their terminals or messages.",
                self.agents.len(),
                self.hosts.len()
            );
        }
        if q.kind == Hosts && q.terms.is_empty() {
            return format!(
                "I see {} connected hosts, including {}.",
                self.hosts.len(),
                self.hosts
                    .iter()
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let (mut agents, partial) = self.match_agents(&q.terms);
        if agents.is_empty() && !q.terms.is_empty() {
            return "I couldn't match that name on the connected hosts. Try the project or tab name.".into();
        }
        if q.others && !q.terms.is_empty() {
            agents = self
                .agents
                .iter()
                .filter(|a| !agents.iter().any(|b| a.key() == b.key()))
                .collect();
        }
        let mut out = if partial && agents.len() > 1 {
            "I found several possible matches. ".to_owned()
        } else if partial {
            "Only a partial label match. ".to_owned()
        } else {
            String::new()
        };
        if q.kind == Projects {
            let names = agents
                .iter()
                .map(|a| &a.project)
                .collect::<std::collections::BTreeSet<_>>();
            if names.is_empty() {
                return "I see no projects with connected agents.".into();
            }
            let list = names
                .iter()
                .take(5)
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return format!("{out}I see agents in {list}.");
        }
        if q.kind == Details {
            out.push_str("I can see labels and status, but I can't see their code, messages or terminal output. ");
        }
        if q.kind == Recent {
            let minutes = self.coverage(now).as_secs() / 60;
            let window = match minutes {
                0 => "less than a minute".to_owned(),
                1 => "about a minute".to_owned(),
                n => format!("{n} minutes"),
            };
            agents.retain(|a| a.recent(now).is_some());
            agents.sort_by_key(|a| a.recent(now));
            if agents.is_empty() {
                return format!(
                    "{out}I've been watching for {window}. I haven't seen the connected agents working in that window."
                );
            }
            out.push_str(&format!(
                "I've been watching for {window} and have seen {} {} working.",
                agents.len(),
                if agents.len() == 1 { "agent" } else { "agents" }
            ));
        } else {
            agents.sort_by_key(|a| (!a.needs_input, a.state != State::Blocked, !a.working()));
            let filtered = match q.kind {
                Working => Some("working"),
                Idle => Some("idle"),
                Blocked => Some("blocked"),
                _ => None,
            };
            if let Some(state) = filtered {
                agents.retain(|a| match q.kind {
                    Working => a.working(),
                    Idle => a.state == State::Idle && !a.needs_input,
                    Blocked => a.state == State::Blocked,
                    _ => false,
                });
                if agents.is_empty() {
                    return format!("{out}I don't see any {state} agents in that group.");
                }
                if agents.len() > 1 {
                    out.push_str(&format!("{} agents are {state}.", agents.len()));
                }
            } else if agents.len() != 1 {
                let pending = agents.iter().filter(|a| a.needs_input).count();
                let working = agents.iter().filter(|a| a.working()).count();
                if q.kind == Attention && pending == 0 {
                    return format!("{out}No agents are asking for input.");
                }
                out.push_str(&format!(
                    "{} agents, {working} working. {}",
                    agents.len(),
                    match pending {
                        0 => "None need input.".into(),
                        1 => "One needs input.".into(),
                        n => format!("{n} need input."),
                    }
                ));
                if q.kind == Attention || (q.terms.is_empty() && pending > 0) {
                    agents.retain(|a| a.needs_input)
                } else if q.terms.is_empty() && working > 0 {
                    agents.retain(|a| a.working())
                }
            }
        }
        for a in agents.iter().take(3) {
            let mut line = format!("{} on {} {}", a.name(), a.host, a.status());
            if q.kind == Recent
                && !a.working()
                && let Some(elapsed) = a.recent(now)
            {
                let minutes = elapsed.as_secs() / 60;
                line.push_str(&match minutes {
                    0 => ", last seen working less than a minute ago".into(),
                    1 => ", last seen working about a minute ago".into(),
                    n => format!(", last seen working {n} minutes ago"),
                });
            }
            if out.len() + line.len() > 480 {
                break;
            }
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ')
            }
            out.push_str(&line);
            out.push('.');
        }
        out.trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spoken_names() {
        let f = Feed::default();
        f.publish(serde_json::from_value(json!({"hosts":["desk"],"offline":0,"agents":[
            {"host":"desk","project":"Orchid","task":"orchid-os1","state":"idle","needs_input":false},
            {"host":"desk","project":"Orchid","task":"Other","state":"working","needs_input":false}
        ]})).unwrap()).unwrap();
        let result = f
            .answer(
                "How is the agent working on Orchid OS init doing?",
                &[],
                true,
            )
            .unwrap();
        assert!(
            result.contains("partial")
                && result.contains("orchid-os1")
                && !result.contains("Other")
        );
        assert!(
            f.answer("What's the status of my missing agent?", &[], true)
                .unwrap()
                .contains("couldn't match")
        );
        assert!(
            f.answer("What are my agents up to?", &[], true)
                .unwrap()
                .contains("2 agents")
        );
    }

    #[test]
    fn privacy_and_expiry() {
        let f = Feed::default();
        let q = "Hey, the agent that's working on the Orchid OS init system right now, how is it doing?";
        let snapshot = || {
            serde_json::from_value(json!({"hosts":["desk"],"offline":1,"agents":[
            {"host":"desk","project":"Orchid-OS","task":"init","state":"blocked","needs_input":true},
            {"host":"desk","project":"Garden","task":"submit","state":"working","needs_input":false}
        ]})).unwrap()
        };
        f.publish(snapshot()).unwrap();
        assert_eq!(f.attention(), Some(1));
        let answer = f.answer(q, &[], true).unwrap();
        assert!(answer.contains("init in Orchid-OS") && !answer.contains("Garden"));
        assert!(
            f.answer("Does it need input?", &[q], true)
                .unwrap()
                .contains("Orchid")
        );
        assert!(
            f.answer("What about garden?", &[q], true)
                .unwrap()
                .contains("working")
        );
        assert!(
            !f.answer("Does anyone need me?", &[], false)
                .unwrap()
                .contains("Orchid")
        );
        assert!(f.answer("What is a travel agent?", &[], true).is_none());
        assert!(
            f.answer("Tell the agent to stop", &[], true)
                .unwrap()
                .contains("can't")
        );
        *f.0.write().unwrap() = Some((Instant::now() - TTL, snapshot()));
        assert_eq!(f.attention(), None);
        assert_eq!(f.view(), json!({"fresh":false,"briefing":UNAVAILABLE}));
        assert_eq!(f.answer(q, &[], true).unwrap(), UNAVAILABLE);
    }

    #[test]
    fn joined_abbreviations_offer_candidates_without_matching_unrelated_dev_tabs() {
        let f = Feed::default();
        let mut data = example(false);
        data.agents[1].task = "abc-build".into();
        data.agents[2].task = "abc-docs".into();
        f.publish(data).unwrap();
        let answer = f
            .answer("What's going on with the XYABC dev agents?", &[], true)
            .unwrap();
        assert!(
            answer.contains("possible matches")
                && answer.contains("abc-build")
                && answer.contains("abc-docs")
                && !answer.contains("Pocket-dev"),
            "{answer}"
        );
        let missing = f
            .answer("How is the missing dev agent doing?", &[], true)
            .unwrap();
        assert!(missing.contains("couldn't match"));
    }

    fn example(working: bool) -> Snapshot {
        serde_json::from_value(json!({"hosts":["desk"],"offline":0,"agents":[
            {"host":"desk","project":"Orchid","task":"Pocket-dev","state":if working {"working"}else{"idle"},"needs_input":false},
            {"host":"desk","project":"Garden","task":"Seedlings","state":"working","needs_input":false},
            {"host":"desk","project":"Tools","task":"Lint","state":"idle","needs_input":false}
        ]})).unwrap()
    }

    #[test]
    fn quick_status_requires_a_fresh_complete_match() {
        let f = Feed::default();
        let named = "Is the Pocket dev agent still busy?";
        assert!(f.quick_answer(None, named, &[]).is_none());
        f.publish(example(true)).unwrap();
        assert!(
            f.quick_answer(None, named, &[])
                .unwrap()
                .text
                .contains("Pocket-dev")
        );
        for phrase in [
            "Is the Pocket agent busy?",
            "Could we get a Claude agent on it?",
            "Tell Pocket dev to stop",
            "Is the missing agent up?",
        ] {
            assert!(f.quick_answer(None, phrase, &[]).is_none(), "{phrase}");
        }
        assert!(
            f.quick_answer(None, "Which agents are working?", &[])
                .is_some()
        );
    }

    #[test]
    fn follows_agent_across_questions_but_allows_topic_change() {
        let f = Feed::default();
        f.publish(example(false)).unwrap();
        let first = "Can you please update me on the status of the Pocket dev agent thread?";
        let second = "Does it need input?";
        let third = "Which host is it on?";
        assert!(f.answer(first, &[], true).unwrap().contains("Pocket-dev"));
        for text in [
            "Is it still idle?",
            "What is it working on?",
            "Why is it idle?",
            "What changed?",
            "What about that agent?",
        ] {
            let answer = f
                .answer(
                    text,
                    &["Can you see its terminal output?", third, second, first],
                    true,
                )
                .unwrap();
            assert!(
                answer.contains("Pocket-dev") && !answer.contains("Seedlings"),
                "{text} => {answer}"
            );
        }
        let details = f
            .answer("Can you see its terminal output?", &[first], true)
            .unwrap();
        assert!(details.contains("can't see") && details.contains("is idle"));
        for text in [
            "Where are the things we worked on lately?",
            "Which of our projects have been active lately in Side 2D?",
            "So which agents had recent activity?",
            "Which agents have been active lately?",
            "Who else is working?",
        ] {
            let reply = f.answer(text, &[first], true).unwrap();
            assert!(
                reply.contains("Seedlings") && !reply.contains("Pocket-dev"),
                "{text} => {reply}"
            );
        }
        assert!(
            f.answer(
                "Which of our projects have been active lately in Side 2D?",
                &[],
                true
            )
            .is_some()
        );
        assert!(
            f.answer("What agents have had activity recently?", &[], true)
                .is_some()
        );
        assert!(
            f.answer(
                "Didn't you just tell me about the Pocket deaf agent?",
                &[first],
                true
            )
            .unwrap()
            .contains("Pocket-dev")
        );
        assert!(
            f.answer("What about the weather?", &[first], true)
                .is_none()
        );
        assert!(f.answer("How do trees grow?", &[first], true).is_none());
        assert!(
            f.answer("Which hosts are connected?", &[first], true)
                .unwrap()
                .contains("desk")
        );
        assert!(
            f.answer("What projects can you see?", &[first], true)
                .unwrap()
                .contains("Garden")
        );
        assert!(
            f.answer("Who is idle?", &[first], true)
                .unwrap()
                .contains("Lint")
        );
        assert!(
            f.answer("What can you see?", &[first], true)
                .unwrap()
                .contains("input requests")
        );
    }

    #[test]
    fn observations_are_bounded_and_require_continuous_identity() {
        let now = Instant::now();
        let mut old = example(true);
        old.observe(None, now - Duration::from_secs(300));
        let mut idle = example(false);
        idle.observe(Some(&old), now);
        let q = Question::parse("Which Side2 agents had recent activity?", &[]).unwrap();
        let answer = idle.response(&q, now);
        assert!(
            answer.contains("Pocket-dev")
                && answer.contains("5 minutes ago")
                && !answer.contains("Lint"),
            "{answer}"
        );
        assert_eq!(idle.recent(now)["observed_seconds"], 300);
        assert_eq!(idle.recent(now)["agents"].as_array().unwrap().len(), 2);
        assert!(!idle.response(&q, now + WINDOW).contains("Pocket-dev"));
        let mut other = example(false);
        other.agents[0].host = "other".into();
        other.observe(Some(&old), now);
        assert!(other.agents[0].last_working.is_none());
        let mut duplicate = example(false);
        duplicate.agents.push(example(false).agents.remove(0));
        duplicate.observe(Some(&old), now);
        assert!(duplicate.agents[0].last_working.is_none());
        let f = Feed::default();
        *f.0.write().unwrap() = Some((now - TTL, old));
        f.publish(example(false)).unwrap();
        assert!(!f.view()["recent"].to_string().contains("Pocket-dev"));
        assert_eq!(f.view()["recent"]["observed_seconds"], 0);
    }
}

pub fn group_targets<'a>(
    s: &'a crate::observer::Snapshot,
    target: &str,
) -> Vec<&'a crate::observer::Agent> {
    let terms = intent::Utterance::new(target).terms();
    let all = matches!(
        words(target).join(" ").as_str(),
        "all" | "all agents" | "all running agents" | "all working agents"
    );
    group_targets_by_terms(s, &terms, all)
}
fn group_targets_by_terms<'a>(
    s: &'a crate::observer::Snapshot,
    terms: &[String],
    all: bool,
) -> Vec<&'a crate::observer::Agent> {
    s.agents
        .iter()
        .filter(|a| {
            let labels = labels(&[&a.host, &a.project, &a.tab, &a.task]);
            all || (!terms.is_empty() && terms.iter().all(|t| labels.contains(t)))
        })
        .collect()
}

pub fn targets<'a>(
    s: &'a crate::observer::Snapshot,
    target: &str,
) -> Vec<&'a crate::observer::Agent> {
    matching(s, &intent::Utterance::new(target).terms())
}

/// Empty denotes the watch inbox. Match the control phrase separately from
/// the target so unrelated "let me know" questions stay on the chat path.
pub fn watch_target(text: &str, prior: &[&str]) -> Option<String> {
    let tokens = words(text);
    let phrase = tokens.join(" ");
    let p = phrase
        .trim_start_matches("hey familiar ")
        .trim_start_matches("can you ")
        .trim_start_matches("could you ")
        .trim_start_matches("please ");
    if matches!(
        p,
        "list my watches"
            | "show my watches"
            | "any agent notifications"
            | "check my notifications"
            | "what are my agent watches"
            | "list agent watches"
    ) {
        return Some(String::new());
    }
    if let Some(target) = p
        .strip_prefix("watch the agent ")
        .or_else(|| p.strip_prefix("watch agent "))
    {
        return Some(target.into());
    }
    let rest = [
        "let me know when ",
        "notify me when ",
        "tell me when ",
        "alert me when ",
    ]
    .iter()
    .find_map(|prefix| p.strip_prefix(prefix))?;
    if !(rest
        .split_whitespace()
        .any(|word| matches!(word, "agent" | "shell" | "side2" | "session"))
        || rest.contains("current round")
        || !prior.is_empty())
    {
        return None;
    }
    let target = [
        " is done",
        " s done",
        " is finished",
        " is idle",
        " finishes",
        " has finished",
        " completes",
        " stops working",
        " needs input",
        " becomes idle",
    ]
    .iter()
    .filter_map(|p| rest.split_once(p).map(|(name, _)| name))
    .min_by_key(|s| s.len())?;
    if matches!(target, "it" | "that agent" | "that session" | "they") {
        return prior.first().map(|q| q.to_string());
    }
    Some(target.to_owned())
}

#[cfg(test)]
mod watch_questions {
    use super::*;
    #[test]
    fn select_only_clear_agent_watches() {
        let q = "Please let me know when the pocket-dev agent is done with its current round.";
        assert_eq!(
            watch_target(q, &[]).as_deref(),
            Some("the pocket dev agent")
        );
        assert_eq!(
            watch_target("Notify me when it finishes", &["how is pocket-dev?"]).as_deref(),
            Some("how is pocket-dev?")
        );
        assert_eq!(watch_target("Show my watches", &[]).as_deref(), Some(""));
        assert!(watch_target("let me know when the timer is done", &[]).is_none());
        assert!(watch_target("watch a video", &[]).is_none());
    }
}
