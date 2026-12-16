//! Read-only federation snapshots. No Side2 credentials, remote execution,
//! terminal text, or language model are involved in this service.
use crate::server::{Failure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::RwLock,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(30);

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
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    hosts: Vec<String>,
    offline: u16,
    agents: Vec<Agent>,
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
    pub fn publish(&self, data: Snapshot) -> Result<()> {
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
        *self.0.write().unwrap() = Some((Instant::now(), data));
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
                "agents":s.agents,"briefing":s.summary(&[],false)})
            }
        })
    }
    // Resolve only status requests here. Never send snapshots to chat or search.
    pub fn answer(&self, text: &str, previous: Option<&str>, allowed: bool) -> Option<String> {
        let tokens = words(text);
        let contains = |list: &[&str]| tokens.iter().any(|w| list.contains(&w.as_str()));
        let phrase = format!(" {} ", tokens.join(" "));
        let side = contains(&["side2", "side2d"])
            || phrase.contains(" side two ")
            || phrase.contains(" side 2 ");
        let attention = [
            " need me ",
            " needs me ",
            " need input ",
            " needs input ",
            " my input ",
            " waiting on me ",
            " waiting for me ",
            " need my attention ",
            " needs my attention ",
            " pending input ",
        ]
        .iter()
        .any(|s| phrase.contains(s));
        let agents = contains(&["agent", "agents", "fleet", "codex", "claude"]);
        let request = contains(&[
            "how",
            "up",
            "summary",
            "overview",
            "attention",
            "waiting",
            "status",
            "working",
            "still",
            "doing",
            "running",
            "update",
            "progress",
            "blocked",
            "idle",
            "busy",
            "active",
            "check",
            "stuck",
            "pending",
            "report",
            "going",
            "happening",
            "need",
            "needs",
            "briefing",
            "list",
            "show",
            "which",
            "any",
            "approve",
            "tell",
            "send",
            "stop",
            "restart",
        ]);
        let follow = previous.is_some()
            && (phrase.contains(" what about ")
                || (request
                    && contains(&[
                        "they", "it", "them", "that", "those", "who", "which", "still",
                    ])));
        if !(side || attention || (agents && (request || contains(&["my", "our"]))) || follow) {
            return None;
        }
        if !allowed {
            return Some("This device doesn't have access to agent status.".into());
        }
        if contains(&[
            "send", "approve", "answer", "reject", "cancel", "restart", "stop", "kill", "reply",
            "message",
        ]) || phrase.contains(" tell the agent ")
        {
            return Some(
                "I can read agent status, but I can't send messages or take action.".into(),
            );
        }
        let mut terms = keywords(tokens);
        if terms.is_empty()
            && follow
            && let Some(prev) = previous
        {
            terms = keywords(words(prev));
        }
        Some(
            self.read(|v| {
                v.map_or_else(|| UNAVAILABLE.into(), |(s, _)| s.summary(&terms, attention))
            }),
        )
    }
}
const UNAVAILABLE: &str = "I don't have a current Side2 update. Please try again shortly.";

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn keywords(tokens: Vec<String>) -> Vec<String> {
    const COMMON: &str = "about across active agent agents all an and any anybody anyone anything are ask at attention
        be blocked brief briefing busy by can check connected could currently do does doing everyone
        everything federation fleet for from get give going happening has have hey how idle in input is
        it its just list me my need needs now of on or our out overview peers pending please progress
        project projects quick report right running short show side side2 side2d something status still
        stuck summary system task tasks tell that the their them there they this those to today two
        up update us waiting what which who with work working would you your";
    let mut terms: Vec<_> = tokens
        .into_iter()
        .filter(|t| t.len() > 1 && !COMMON.split_ascii_whitespace().any(|w| w == t))
        .collect();
    terms.sort_unstable();
    terms.dedup();
    terms
}

impl Snapshot {
    fn summary(&self, terms: &[String], attention_only: bool) -> String {
        // Spoken project names often omit the numeric suffix on a tab.
        // Only offer a partial match when two distinct words agree. State
        // the uncertainty and use the actual label, never an inferred task.
        let mut agents = Vec::new();
        let mut best = 0;
        for a in &self.agents {
            let labels = words(&format!("{} {} {}", a.project, a.task, a.host));
            let score = terms
                .iter()
                .filter(|t| {
                    labels.iter().any(|l| {
                        l == *t || l.trim_end_matches(|c: char| c.is_ascii_digit()) == t.as_str()
                    })
                })
                .count();
            if score < terms.len() && score < 2 {
                continue;
            }
            if score > best {
                best = score;
                agents.clear();
            }
            if score == best {
                agents.push(a);
            }
        }
        let mut result = if agents.is_empty() && !terms.is_empty() {
            "I couldn't match that name on the connected hosts.".to_owned()
        } else {
            let pending = agents.iter().filter(|a| a.needs_input).count();
            let working = agents
                .iter()
                .filter(|a| a.state == State::Working && !a.needs_input)
                .count();
            agents.sort_by_key(|a| {
                (
                    !a.needs_input,
                    a.state != State::Blocked,
                    a.state != State::Working,
                )
            });
            let mut out = if agents.len() == 1 {
                String::new()
            } else if attention_only && pending == 0 {
                "No agents are asking for input.".into()
            } else {
                format!(
                    "{} agents, {working} working. {}",
                    agents.len(),
                    match pending {
                        0 => "None need input.".into(),
                        1 => "One needs input.".into(),
                        n => format!("{n} need input."),
                    }
                )
            };
            for a in agents
                .iter()
                .filter(|a| {
                    agents.len() == 1
                        || !terms.is_empty()
                        || a.needs_input
                        || (!attention_only && pending == 0 && a.state == State::Working)
                })
                .take(3)
            {
                let state = if a.needs_input {
                    "needs your input"
                } else {
                    match a.state {
                        State::Idle => "is idle",
                        State::Working => "is working",
                        State::Blocked => "is blocked",
                        State::Unknown => "has no reported state",
                    }
                };
                let name = if a.task == a.project {
                    a.project.clone()
                } else {
                    format!("{} in {}", a.task, a.project)
                };
                if out.len() + name.len() + a.host.len() > 480 {
                    break;
                }
                if !out.is_empty() {
                    out.push(' ')
                }
                out.push_str(&format!("{name} on {} {state}.", a.host));
            }
            out
        };
        if !agents.is_empty() && best < terms.len() {
            result.insert_str(0, "Only a partial label match. ");
        }
        match self.offline {
            0 => {}
            1 => result.push_str(" One peer is offline."),
            n => result.push_str(&format!(" {n} peers are offline.")),
        }
        result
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
                None,
                true,
            )
            .unwrap();
        assert!(
            result.contains("partial")
                && result.contains("orchid-os1")
                && !result.contains("Other")
        );
        assert!(
            f.answer("What's the status of my missing agent?", None, true)
                .unwrap()
                .contains("couldn't match")
        );
        assert!(
            f.answer("What are my agents up to?", None, true)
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
        let answer = f.answer(q, None, true).unwrap();
        assert!(answer.contains("init in Orchid-OS") && !answer.contains("Garden"));
        assert!(
            f.answer("Does it need input?", Some(q), true)
                .unwrap()
                .contains("Orchid")
        );
        assert!(
            f.answer("What about garden?", Some(q), true)
                .unwrap()
                .contains("working")
        );
        assert!(
            !f.answer("Does anyone need me?", None, false)
                .unwrap()
                .contains("Orchid")
        );
        assert!(f.answer("What is a travel agent?", None, true).is_none());
        assert!(
            f.answer("Tell the agent to stop", None, true)
                .unwrap()
                .contains("can't")
        );
        *f.0.write().unwrap() = Some((Instant::now() - TTL, snapshot()));
        assert_eq!(f.attention(), None);
        assert_eq!(f.view(), json!({"fresh":false,"briefing":UNAVAILABLE}));
        assert_eq!(f.answer(q, None, true).unwrap(), UNAVAILABLE);
    }
}
