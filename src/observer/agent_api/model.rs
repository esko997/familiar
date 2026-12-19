use super::{Problem, protocol};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Internal metadata only. Deliberately no Serialize or catch-all fields.
/// A caller presenting a target must omit the opaque session_ref.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Snapshot {
    pub host: String,
    pub daemon_id: String,
    pub epoch: String,
    pub cursor: String,
    pub active_space_id: Option<String>,
    pub spaces: Vec<Space>,
    pub tabs: Vec<Tab>,
    pub sessions: Vec<Session>,
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Space {
    pub space_id: String,
    pub name: String,
    pub active_tab_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Tab {
    pub space_id: String,
    pub tab_id: String,
    pub title: String,
    pub active_session_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub harness: String,
    pub profile_id: String,
    pub space_ids: Vec<String>,
    pub label: String,
}

fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Session {
    #[serde(deserialize_with = "nullable")]
    pub space_id: String,
    #[serde(deserialize_with = "nullable")]
    pub tab_id: String,
    pub session_id: String,
    pub session_ref: String,
    pub name: String,
    pub alive: bool,
    #[serde(deserialize_with = "nullable")]
    pub harness: String,
    pub state: String,
    #[serde(default)]
    pub needs_input: bool,
    pub round_id: Option<String>,
    pub round_state: Option<String>,
    pub round_source: Option<String>,
    pub outcome: Option<String>,
    pub owned: bool,
    pub can_message: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Receipt {
    pub host: String,
    pub request_id: String,
    pub status: String,
    pub session_id: Option<String>,
    pub session_ref: Option<String>,
}

pub(super) fn id(s: &str) -> bool {
    !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u64>().is_ok()
}

pub(super) fn opaque(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

pub(super) fn label(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.trim() == s
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ._+-()".contains(c))
}

// Blank an unusable label instead of synthesizing a different, matchable name.
fn clean(s: &mut String) {
    if !label(s) {
        s.clear();
    }
}

impl Snapshot {
    pub(super) fn parse(host: &str, value: Value) -> Result<Self, Problem> {
        let mut data: Self = serde_json::from_value(value).map_err(|_| Problem::Invalid)?;
        if data.host != host
            || !id(&data.daemon_id)
            || !id(&data.epoch)
            || !(data.cursor == "0" || id(&data.cursor))
            || data.spaces.len() > 2048
            || data.tabs.len() > 2048
            || data.sessions.len() > 2048
            || data.profiles.len() > 64
        {
            return Err(Problem::Invalid);
        }

        // Resolve only within this exact host/epoch. A malformed/ambiguous
        // identity invalidates the snapshot rather than choosing the first.
        let mut spaces = HashSet::new();
        for space in &mut data.spaces {
            if !id(&space.space_id)
                || !spaces.insert(space.space_id.as_str())
                || !space.active_tab_id.as_deref().is_none_or(id)
            {
                return Err(Problem::Invalid);
            }
            clean(&mut space.name);
        }
        if data
            .active_space_id
            .as_ref()
            .is_some_and(|v| !spaces.contains(v.as_str()))
        {
            return Err(Problem::Invalid);
        }
        let mut tabs = HashMap::new();
        for tab in &mut data.tabs {
            if !id(&tab.tab_id)
                || !spaces.contains(tab.space_id.as_str())
                || tabs
                    .insert(tab.tab_id.as_str(), tab.space_id.as_str())
                    .is_some()
                || !tab.active_session_id.as_deref().is_none_or(id)
            {
                return Err(Problem::Invalid);
            }
            clean(&mut tab.title);
        }
        let mut profiles = HashSet::new();
        for p in &mut data.profiles {
            if !protocol::peer_id(&p.profile_id)
                || !profiles.insert(&p.profile_id)
                || p.space_ids.is_empty()
                || p.space_ids.len() > 128
                || p.space_ids.iter().any(|s| !spaces.contains(s.as_str()))
            {
                return Err(Problem::Invalid);
            }
            clean(&mut p.label);
        }

        let mut ids = HashSet::new();
        let mut refs = HashSet::new();
        for s in &mut data.sessions {
            if !id(&s.session_id)
                || !ids.insert(&s.session_id)
                || !opaque(&s.session_ref)
                || !refs.insert(&s.session_ref)
                || !s.round_id.as_deref().is_none_or(opaque)
            {
                return Err(Problem::Invalid);
            }
            // Mirrored or detached sessions have no trusted location.
            if s.tab_id.is_empty() && s.space_id.is_empty() && !s.can_message {
                continue;
            }
            if tabs.get(s.tab_id.as_str()).copied() != Some(s.space_id.as_str()) {
                return Err(Problem::Invalid);
            }
            clean(&mut s.name);
            if !protocol::peer_id(&s.harness) {
                s.harness.clear();
            }
            if !s.alive {
                s.state = "exited".into();
            } else if !matches!(s.state.as_str(), "working" | "blocked" | "idle" | "exited") {
                s.state = "unknown".into();
            }
            s.needs_input |= s.state == "blocked";
            s.round_state = s
                .round_state
                .take()
                .filter(|v| matches!(v.as_str(), "active" | "ended"));
            s.round_source = s
                .round_source
                .take()
                .filter(|v| matches!(v.as_str(), "observed" | "reported"));
            s.outcome = s
                .outcome
                .take()
                .filter(|v| matches!(v.as_str(), "completed" | "failed" | "cancelled"));
            s.can_message &= s.alive
                && !s.needs_input
                && s.state == "idle"
                && s.round_state.as_deref() != Some("active")
                && !s.harness.is_empty();
        }
        data.sessions.retain(|s| !s.tab_id.is_empty());
        Ok(data)
    }
}

impl Receipt {
    pub(super) fn parse(
        host: &str,
        request_id: &str,
        status: Option<&str>,
        target: Option<(&str, &str)>,
        value: Value,
    ) -> Result<Self, Problem> {
        // A malformed receipt after a write must never invite another write.
        let data: Self = serde_json::from_value(value).map_err(|_| Problem::Uncertain)?;
        if data.host != host
            || data.request_id != request_id
            || !matches!(data.status.as_str(), "submitted" | "launched" | "rejected")
            || status.is_some_and(|expected| expected != data.status)
        {
            return Err(Problem::Uncertain);
        }
        match (data.session_id.as_deref(), data.session_ref.as_deref()) {
            (None, None) => {}
            (Some(sid), Some(reference))
                if id(sid) && opaque(reference) && target.is_none_or(|t| t == (sid, reference)) => {
            }
            _ => return Err(Problem::Uncertain),
        }
        Ok(data)
    }
}
