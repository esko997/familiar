//! One explicitly enabled personal workspace. SIDE2 remains the source of
//! truth. No text in this workspace can ask a tool to take an action.
mod dialogue;
mod digest;
mod intent;
mod ledger;
mod pilot;
mod preferences;
mod worker;
use super::{App, Failure, Identity, Result, Scope, Shared};
use crate::observer::Agent;
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::{path::Path, time::Duration};
use uuid::Uuid;

pub(super) use dialogue::{Response, evidence, read_only, resolve, respond};
pub(super) use digest::Thinking;
pub(super) use ledger::{
    WorkingMemory, acknowledge, dismiss, forget, inspect, notices, set_mode, spawn_compaction,
};
pub(super) use preferences::style;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Workspace {
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    fleet: bool,
    #[serde(skip)]
    reader: Option<crate::observer::agent_api::Fleet>,
    pub(super) pilot_until: Option<i64>,
    #[serde(skip)]
    trial: Option<SqlitePool>,
    #[serde(default)]
    learn_preferences: bool,
    summarizer: Option<digest::Selector>,
    // Opting into digest classification alone is not consent to share a
    // collection of work facts with the conversational model.
    pub(super) harness: Option<digest::Harness>,
}

fn hash(value: Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

// Opaque IDs on the agent API never contain '/'. A round change does not
// discard preferences. A boot, session replacement or observer reset does.
fn thread(a: &Agent) -> String {
    let id = &a.identity;
    let key = id
        .session_id
        .rsplit_once('/')
        .map_or(&id.session_id[..], |(head, _)| head);
    hash(json!([id.peer, id.daemon_id, key]))
}
// One daemon may appear as both the hub and a loopback peer. A peer's
// observer gap nonce is relevant to follow-ups but not duplicate detection.
fn session_key(a: &Agent) -> (String, String) {
    let boot = a
        .identity
        .daemon_id
        .split('/')
        .take(2)
        .collect::<Vec<_>>()
        .join("/");
    let session = a
        .identity
        .session_id
        .rsplit_once('/')
        .map_or(a.identity.session_id.as_str(), |(id, _)| id);
    (boot, session.to_owned())
}
fn round(a: &Agent) -> String {
    hash(json!(a.identity))
}
fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
fn when(app: &App, at: i64) -> String {
    jiff::Timestamp::from_second(at)
        .map(|t| {
            let date = t.to_zoned_datetime(app.upstream.zone.clone());
            let current = jiff::Timestamp::now().to_zoned_datetime(app.upstream.zone.clone());
            date.strftime(if date.year() == current.year() {
                "%b %-d at %-I:%M %p"
            } else {
                "%b %-d, %Y at %-I:%M %p"
            })
            .to_string()
        })
        .unwrap_or_else(|_| "an unknown time".into())
}

impl Workspace {
    pub(super) async fn open(
        root: Option<&Path>,
        db: &SqlitePool,
        observer: bool,
        history: &Path,
    ) -> anyhow::Result<Option<Self>> {
        let Some(root) = root else { return Ok(None) };
        let path = root.join("awareness.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            std::fs::metadata(&path)?.len() <= 16384,
            "oversized awareness configuration"
        );
        let mut cfg: Self = serde_json::from_slice(&std::fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid awareness configuration"))?;
        let valid_source = if cfg.fleet {
            cfg.hosts.is_empty()
        } else {
            (1..=16).contains(&cfg.hosts.len())
        };
        ensure!(
            observer
                && valid_source
                && cfg
                    .hosts
                    .iter()
                    .enumerate()
                    .all(|(n, h)| (1..=64).contains(&h.len())
                        && h.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                        && !cfg.hosts[..n].contains(h)),
            "awareness requires a SIDE2 observer and either fleet discovery or distinct allowed hosts"
        );
        if let Some(model) = &cfg.summarizer {
            model.validate()?;
        }
        if let Some(model) = &cfg.harness {
            model.validate()?;
        }
        if let Some(until) = cfg.pilot_until {
            if until <= now() {
                return Ok(None);
            }
            ensure!(until <= now() + 48 * 3600, "pilot cannot exceed 48 hours");
            cfg.trial = Some(pilot::open(history, until).await?);
        }
        if cfg.fleet {
            cfg.reader = Some(crate::observer::agent_api::Fleet::open(root)?);
        }
        sqlx::raw_sql(include_str!("awareness/schema.sql"))
            .execute(cfg.trial.as_ref().unwrap_or(db))
            .await?;
        Ok(Some(cfg))
    }
    fn active(&self) -> bool {
        self.pilot_until.is_none_or(|until| now() < until)
    }
    fn members(&self) -> Vec<String> {
        self.reader
            .as_ref()
            .map_or_else(|| self.hosts.clone(), |f| f.members())
    }
    fn allowed(&self) -> String {
        json!(self.members()).to_string()
    }
}
impl App {
    pub(in crate::server) fn work_db(&self) -> &SqlitePool {
        self.awareness
            .as_ref()
            .and_then(|cfg| cfg.trial.as_ref())
            .unwrap_or(&self.db)
    }
    pub(super) fn tool_harness(&self, client: &Identity) -> bool {
        self.workspace(client)
            .is_some_and(|cfg| cfg.harness.is_some())
    }
    pub(super) fn workspace(&self, client: &Identity) -> Option<&Workspace> {
        self.awareness
            .as_ref()
            .filter(|cfg| cfg.active() && client.can(Scope::Awareness))
    }
}
fn mentions_named_label(padded_words: &str, label: &str) -> bool {
    let key = intent::words(label);
    if key.is_empty() {
        return false;
    }
    let needle = format!(" {key} ");
    padded_words.match_indices(&needle).any(|(idx, _)| {
        let before = &padded_words[..idx];
        !(before.ends_with(" a") || before.ends_with(" an"))
    })
}

// Block public lookup for personal work paraphrases before the model makes
// a tool choice. A familiar project name alone ("Maps") is ambiguous.
pub(super) fn private_topic(app: &App, client: &Identity, text: &str) -> bool {
    let Some(cfg) = app.workspace(client) else {
        return false;
    };
    let s = format!(" {} ", intent::words(text));
    let has = |keys: &[&str]| keys.iter().any(|word| s.contains(&format!(" {word} ")));
    if has(&[
        "side2",
        "side 2",
        "my agent",
        "my agents",
        "our agents",
        "my team",
        "our team",
        "our project",
        "my project",
        "my projects",
        "our projects",
        "holding anybody up",
        "holding anyone up",
        "who needs me",
        "they asking me to",
        "they need from me",
        "waiting on me",
        "my input",
        "our decision",
    ]) {
        return true;
    }
    if !has(&[
        "we",
        "our",
        "my",
        "their",
        "team",
        "crew",
        "they",
        "agent",
        "agents",
        "working on",
        "progress",
        "loose ends",
        "blocked",
        "asked",
        "tab",
        "session",
        "decision",
        "decisions",
    ]) {
        return false;
    }
    let members = cfg.members();
    members.iter().any(|host| mentions_named_label(&s, host))
        || app.sessions().is_some_and(|view| {
            view.agents.iter().any(|a| {
                members.contains(&a.host)
                    && [&a.project, &a.tab, &a.task]
                        .into_iter()
                        .any(|label| !label.is_empty() && mentions_named_label(&s, label))
            })
        })
}

// Even an otherwise well formed model answer is not evidence of what
// another agent said or did. Ask for clarification if the router skipped
// the read. Keep ordinary advice and how-to questions available.
pub(super) fn needs_evidence(app: &App, client: &Identity, text: &str) -> bool {
    if !private_topic(app, client, text) {
        return false;
    }
    let s = format!(" {} ", intent::words(text));
    let has = |keys: &[&str]| keys.iter().any(|w| s.contains(&format!(" {w} ")));
    !has(&[
        "how to",
        "how can i",
        "how do i",
        "should",
        "would",
        "suppose",
        "imagine",
        "example",
    ]) && has(&[
        "who",
        "which",
        "what",
        "status",
        "busy",
        "working",
        "latest",
        "needs me",
        "update",
        "agreed",
        "decided",
        "blocked",
        "unblock",
        "waiting",
        "asking",
        "progress",
        "holding anybody up",
        "holding anyone up",
    ])
}

pub(super) const UNVERIFIED: &str =
    "I couldn't verify that from SIDE2. Which agent or project should I check?";

pub(super) use worker::start;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indefinite_article_prevents_generic_noun_matching_host_label() {
        let generic = format!(
            " {} ",
            intent::words("A studio opens at 9:00. What is the earliest time we can wrap?")
        );
        assert!(!mentions_named_label(&generic, "studio"));

        let specific = format!(" {} ", intent::words("What is running on studio?"));
        assert!(mentions_named_label(&specific, "studio"));

        let mixed = format!(
            " {} ",
            intent::words("We ran a studio test on studio — what happened?")
        );
        assert!(mentions_named_label(&mixed, "studio"));

        let project = format!(" {} ", intent::words("What did we decide for Maps?"));
        assert!(mentions_named_label(&project, "Maps"));
    }
}
