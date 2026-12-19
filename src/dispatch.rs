//! Agent launches and messages via the dedicated Side2 agent.v1 API.
//! Review a single resolved destination, then verify it again at confirmation.
//! No command execution, terminal input, transcript reads or fallback routes.
mod intent;
mod receipts;
#[cfg(test)]
mod tests;

use crate::observer::agent_api::{self as api, Client, Destination, Session, Snapshot};
pub use intent::{Intent, parse};
pub use receipts::{execute, is_existing, lookup, migrate};

#[derive(Debug)]
pub enum Problem {
    Invalid,
    Host,
    Place,
    Profile,
    Agent,
    Ambiguous,
    NotReady,
    Changed,
    Storage,
    Remote(api::Problem),
}

impl Problem {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid => {
                "Specify a host and tab to launch, or an agent name and one plain message."
            }
            Self::Host => "I don't recognize that Side2 host.",
            Self::Place => "Please name an existing Side2 space and tab.",
            Self::Profile => "Please specify an available Side2 launch profile.",
            Self::Agent => "I couldn't find that agent on the selected host.",
            Self::Ambiguous => {
                "Several targets match. Please give a unique name or session number."
            }
            Self::NotReady => "That agent isn't available for messages. Nothing was sent.",
            Self::Changed => "The destination changed. Please review a fresh request.",
            Self::Storage => "I couldn't verify the receipt. Check Side2 before trying again.",
            Self::Remote(error) => error.message(),
        }
    }
}

impl From<api::Problem> for Problem {
    fn from(e: api::Problem) -> Self {
        Self::Remote(e)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Place {
    space_id: String,
    tab_id: String,
    space: String,
    tab: String,
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Launch {
        profile: String,
        label: String,
    },
    Message {
        session_id: String,
        session_ref: String,
        name: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    host: String,
    epoch: String,
    place: Place,
    target: Target,
    intent: Intent,
}

impl Draft {
    pub fn existing(&self) -> bool {
        self.intent.existing()
    }
    pub fn summary(&self) -> String {
        match (&self.target, self.text()) {
            (Target::Launch { .. }, Some(_)) => {
                "Review the agent launch and initial message before confirming."
            }
            (Target::Launch { .. }, None) => "Review the agent launch before confirming.",
            _ => "Review the agent and message before confirming.",
        }
        .into()
    }

    pub fn review(&self) -> String {
        let action = match &self.target {
            Target::Launch { profile, label } => format!("Launch {label} ({profile})"),
            Target::Message {
                session_id, name, ..
            } => format!(
                "Message {} {name} (session {session_id})",
                if self.existing() {
                    "existing agent"
                } else {
                    "owned agent"
                }
            ),
        };
        let host = match &self.intent {
            Intent::Launch {
                host: Some(alias), ..
            }
            | Intent::Message {
                host: Some(alias), ..
            } if !alias.eq_ignore_ascii_case(&self.host) => format!("{alias} ({})", self.host),
            _ => self.host.clone(),
        };
        let mut out = format!(
            "{action}\n{host} / {} / {}",
            self.place.space, self.place.tab
        );
        if let Some(text) = self.text() {
            if matches!(self.target, Target::Launch { .. }) {
                out.push_str("\nMessage once if ready");
            }
            out.push_str("\n\n");
            out.push_str(text);
        }
        out
    }

    fn text(&self) -> Option<&str> {
        match &self.intent {
            Intent::Launch { task, .. } => task.as_deref(),
            Intent::Message { text, .. } => Some(text),
            Intent::Invalid => None,
        }
    }
}

fn one<T>(mut matches: impl Iterator<Item = T>, missing: Problem) -> Result<T, Problem> {
    let item = matches.next().ok_or(missing)?;
    if matches.next().is_some() {
        return Err(Problem::Ambiguous);
    }
    Ok(item)
}

// Only normalize separators and case. Never infer a destination by prefix,
// edit distance, active tab, or whichever agent happens to be idle.
fn key(label: &str) -> String {
    label
        .to_lowercase()
        .replace(['-', '_', ',', '/'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn readable(s: &str) -> bool {
    !s.trim().is_empty()
        && !s.contains(['\u{2028}', '\u{2029}'])
        && !s.chars().any(char::is_control)
}

fn place(snapshot: &Snapshot, space_id: &str, tab_id: &str) -> Result<Place, Problem> {
    let space = one(
        snapshot.spaces.iter().filter(|s| s.space_id == space_id),
        Problem::Place,
    )?;
    let tab = one(
        snapshot
            .tabs
            .iter()
            .filter(|t| t.space_id == space_id && t.tab_id == tab_id),
        Problem::Place,
    )?;
    if !readable(&space.name) || !readable(&tab.title) {
        return Err(Problem::Place);
    }
    Ok(Place {
        space_id: space_id.into(),
        tab_id: tab_id.into(),
        space: space.name.clone(),
        tab: tab.title.clone(),
    })
}

fn launch_place(
    snapshot: &Snapshot,
    spoken: Option<&str>,
    default: Option<&Destination>,
) -> Result<Place, Problem> {
    let requested = spoken.map(key);
    let matches = |space: &str, tab: &str| {
        if let Some(name) = &requested {
            let s = key(space);
            let t = key(tab);
            let phrase = name.strip_prefix("the ").unwrap_or(name);
            let phrase = phrase.strip_suffix(" tab").unwrap_or(phrase);
            phrase == format!("{s} {t}")
                || phrase == format!("{s} tab {t}")
                || phrase == format!("{s} space {t}")
        } else {
            default.is_some_and(|d| d.space == space && d.tab == tab)
        }
    };
    let tab = one(
        snapshot.tabs.iter().filter(|t| {
            snapshot
                .spaces
                .iter()
                .any(|s| s.space_id == t.space_id && matches(&s.name, &t.title))
        }),
        Problem::Place,
    )?;
    place(snapshot, &tab.space_id, &tab.tab_id)
}

fn ready(s: &Session) -> bool {
    s.alive
        && s.can_message
        && !s.needs_input
        && s.state == "idle"
        && !s.harness.is_empty()
        && s.round_state.as_deref() != Some("active")
        && !s.session_ref.is_empty()
        && readable(&s.name)
}

fn select(
    snapshot: &Snapshot,
    intent: Intent,
    default: Option<&Destination>,
) -> Result<Draft, Problem> {
    let (place, target) = match &intent {
        Intent::Invalid => return Err(Problem::Invalid),
        Intent::Launch { place, profile, .. } => {
            let dst = launch_place(snapshot, place.as_deref(), default)?;
            let chosen = profile.as_deref().map(key);
            let fallback = default.and_then(|d| d.profile.as_deref());
            let p = one(
                snapshot
                    .profiles
                    .iter()
                    .filter(|p| p.space_ids.contains(&dst.space_id))
                    .filter(|p| match &chosen {
                        Some(k) => key(&p.profile_id) == *k || key(&p.label) == *k,
                        None => fallback.is_none_or(|id| id == p.profile_id),
                    }),
                Problem::Profile,
            )
            .map_err(|_| Problem::Profile)?;
            if !readable(&p.label) || !readable(&p.profile_id) {
                return Err(Problem::Profile);
            }
            (
                dst,
                Target::Launch {
                    profile: p.profile_id.clone(),
                    label: p.label.clone(),
                },
            )
        }
        Intent::Message { name, .. } => {
            let asked = key(name);
            let s = one(
                snapshot.sessions.iter().filter(|s| {
                    s.alive
                        && match asked.strip_prefix("session ") {
                            Some(id) if id.bytes().all(|b| b.is_ascii_digit()) => {
                                id == s.session_id
                            }
                            _ => key(&s.name) == asked,
                        }
                }),
                Problem::Agent,
            )?;
            if !ready(s) || s.owned == intent.existing() {
                return Err(Problem::NotReady);
            }
            (
                place(snapshot, &s.space_id, &s.tab_id)?,
                Target::Message {
                    session_id: s.session_id.clone(),
                    session_ref: s.session_ref.clone(),
                    name: s.name.clone(),
                },
            )
        }
    };
    if let Some(d) = default
        && let Some(rule) = &d.restrict
    {
        if place.space != d.space
            || place.tab != d.tab
            || place.space_id != rule.space_id
            || place.tab_id != rule.tab_id
        {
            return Err(Problem::Place);
        }
        match &target {
            Target::Launch { profile, .. }
                if d.profile.as_ref() != Some(profile) || rule.session_id.is_some() =>
            {
                return Err(Problem::Profile);
            }
            Target::Message {
                session_id, name, ..
            } if intent.existing()
                && (rule.session_id.as_ref() != Some(session_id)
                    || rule.name.as_ref() != Some(name)) =>
            {
                return Err(Problem::Agent);
            }
            _ => {}
        }
    }
    let draft = Draft {
        host: snapshot.host.clone(),
        epoch: snapshot.epoch.clone(),
        place,
        target,
        intent,
    };
    if draft.text().is_some_and(|t| !api::valid_text(t)) {
        return Err(Problem::Invalid);
    }
    Ok(draft)
}

pub async fn prepare(api: &Client, intent: Intent) -> Result<Draft, Problem> {
    let host = match &intent {
        Intent::Invalid => return Err(Problem::Invalid),
        Intent::Launch { host, .. } | Intent::Message { host, .. } => match host {
            Some(name) => api.resolve(name).ok_or(Problem::Host)?,
            None => api.host(),
        },
    };
    let snapshot = api.snapshot(host).await?;
    if snapshot.host != host {
        return Err(Problem::Host);
    }
    select(&snapshot, intent, api.destination(&snapshot.host))
}
