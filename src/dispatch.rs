//! Agent launches and messages via the dedicated Side2 agent.v1 API.
//! Review a single resolved destination, then verify it again at confirmation.
//! No command execution, terminal input, transcript reads or fallback routes.
mod intent;
mod receipts;
mod spoken;
#[cfg(test)]
mod tests;

use crate::observer::agent_api::{self as api, Client, Destination, Session, Snapshot};
pub use intent::{Intent, parse};
pub use receipts::{execute, is_existing, lookup, migrate};
use spoken::{Query, choose, key};

#[derive(Debug)]
pub enum Problem {
    Invalid,
    LaunchHelp,
    AmbiguousHost,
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
            Self::LaunchHelp => {
                "I can start an agent in an existing Side2 tab. I can't create a space or tab, or name the shell. Say 'Start an agent on' followed by the host name."
            }
            Self::AmbiguousHost => {
                "Several Side2 hosts sound like that. Please use a unique host name or alias."
            }
            Self::Host => {
                "I couldn't match that Side2 host. Please repeat its name or use an alias."
            }
            Self::Place => "Please name an existing Side2 space and tab.",
            Self::Profile => "Please specify an available Side2 launch profile.",
            Self::Agent => "I couldn't find that agent on the selected host.",
            Self::Ambiguous => "Several targets match. Please be more specific.",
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
    close_match: bool,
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
        if self.close_match {
            return "I found a close match. Check the destination before confirming.".into();
        }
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
            Intent::Launch { host, .. } | Intent::Message { host, .. } => host.as_deref(),
            _ => None,
        };
        let mut out = format!("{action}\n");
        if self.close_match {
            let heard = match &self.intent {
                Intent::Launch { place, profile, .. } => {
                    [host, place.as_deref(), profile.as_deref()]
                }
                Intent::Message { name, .. } => [host, Some(name.as_str()), None],
                _ => unreachable!(),
            };
            out.push_str(&format!(
                "Heard {}\nTarget ",
                heard.into_iter().flatten().collect::<Vec<_>>().join(" / ")
            ));
            out.push_str(&self.host);
        } else if let Some(alias) = host.filter(|a| !a.eq_ignore_ascii_case(&self.host)) {
            out.push_str(&format!("{alias} ({})", self.host));
        } else {
            out.push_str(&self.host);
        }
        out.push_str(&format!(" / {} / {}", self.place.space, self.place.tab));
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
            Intent::Invalid | Intent::LaunchHelp => None,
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
) -> Result<(Place, bool), Problem> {
    let requested = spoken
        .map(|s| {
            if !readable(s) {
                return Err(Problem::Invalid);
            }
            let phrase = key(s);
            let phrase = phrase.strip_prefix("the ").unwrap_or(&phrase);
            let phrase = phrase.strip_suffix(" tab").unwrap_or(phrase);
            Query::new(phrase)
        })
        .transpose()?;
    let spaces: std::collections::HashMap<_, _> = snapshot
        .spaces
        .iter()
        .map(|s| (s.space_id.as_str(), s.name.as_str()))
        .collect();
    let (tab, close) = choose(
        snapshot.tabs.iter().filter_map(|t| {
            let space = *spaces.get(t.space_id.as_str())?;
            let tab = &t.title;
            if space.is_empty() || tab.is_empty() {
                return None;
            }
            let score = if let Some(q) = &requested {
                // A tab alone is usable only when it identifies one destination.
                [
                    q.score(tab),
                    q.score(&format!("{space} {tab}")),
                    q.score(&format!("{space} tab {tab}")),
                    q.score(&format!("{space} space {tab}")),
                ]
                .into_iter()
                .flatten()
                .min()?
            } else {
                default.filter(|d| d.space == space && d.tab == *tab)?;
                0
            };
            Some((t, score))
        }),
        Problem::Place,
    )?;
    Ok((place(snapshot, &tab.space_id, &tab.tab_id)?, close))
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
    let (place, target, close_match) = match &intent {
        Intent::Invalid => return Err(Problem::Invalid),
        Intent::LaunchHelp => return Err(Problem::LaunchHelp),
        Intent::Launch { place, profile, .. } => {
            let (dst, close_place) = launch_place(snapshot, place.as_deref(), default)?;
            let chosen = profile.as_deref().map(Query::new).transpose()?;
            let fallback = default.and_then(|d| d.profile.as_deref());
            let (p, close_profile) = choose(
                snapshot
                    .profiles
                    .iter()
                    .filter(|p| p.space_ids.contains(&dst.space_id))
                    .filter_map(|p| {
                        let score = if let Some(q) = &chosen {
                            q.score(&p.profile_id)
                                .into_iter()
                                .chain(q.score(&p.label))
                                .min()?
                        } else if fallback.is_none_or(|id| id == p.profile_id) {
                            0
                        } else {
                            return None;
                        };
                        Some((p, score))
                    }),
                Problem::Profile,
            )?;
            if !readable(&p.label) || !readable(&p.profile_id) {
                return Err(Problem::Profile);
            }
            (
                dst,
                Target::Launch {
                    profile: p.profile_id.clone(),
                    label: p.label.clone(),
                },
                close_place || close_profile,
            )
        }
        Intent::Message { name, .. } => {
            let label = name.to_ascii_lowercase();
            let live = snapshot.sessions.iter().filter(|s| s.alive);
            let (s, close) = if let Some(id) = label.strip_prefix("session ") {
                (
                    one(live.filter(|s| s.session_id == id), Problem::Agent)?,
                    false,
                )
            } else {
                let requested = Query::new(name)?;
                choose(
                    live.filter_map(|s| Some((s, requested.score(&s.name)?))),
                    Problem::Agent,
                )?
            };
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
                close,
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
        close_match,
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
    let (host, close_match) = match &intent {
        Intent::Invalid => return Err(Problem::Invalid),
        Intent::LaunchHelp => return Err(Problem::LaunchHelp),
        Intent::Launch { host, .. } | Intent::Message { host, .. } => match host {
            Some(name) => spoken::host(name, api.host_names())?,
            None => (api.host(), false),
        },
    };
    let snapshot = api.snapshot(host).await?;
    if snapshot.host != host {
        return Err(Problem::Host);
    }
    let mut draft = select(&snapshot, intent, api.destination(&snapshot.host))?;
    draft.close_match |= close_match;
    Ok(draft)
}
