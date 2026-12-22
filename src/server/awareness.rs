//! One explicitly enabled personal workspace. SIDE2 remains the source of
//! truth. No text in this workspace can ask a tool to take an action.
mod dialogue;
mod digest;
mod intent;
mod ledger;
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

pub(super) use dialogue::{read_only, resolve, respond};
pub(super) use ledger::{acknowledge, dismiss, forget, inspect, notices, set_mode};
pub(super) use preferences::style;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workspace {
    hosts: Vec<String>,
    #[serde(default)]
    learn_preferences: bool,
    summarizer: Option<digest::Selector>,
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
        let cfg: Self = serde_json::from_slice(&std::fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid awareness configuration"))?;
        ensure!(
            observer
                && (1..=16).contains(&cfg.hosts.len())
                && cfg
                    .hosts
                    .iter()
                    .enumerate()
                    .all(|(n, h)| (1..=64).contains(&h.len())
                        && h.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                        && !cfg.hosts[..n].contains(h)),
            "awareness requires a SIDE2 observer and distinct allowed hosts"
        );
        if let Some(model) = &cfg.summarizer {
            model.validate()?;
        }
        sqlx::raw_sql(include_str!("awareness/schema.sql"))
            .execute(db)
            .await?;
        Ok(Some(cfg))
    }
    fn allowed(&self) -> String {
        json!(self.hosts).to_string()
    }
}
impl App {
    pub(super) fn workspace(&self, client: &Identity) -> Option<&Workspace> {
        self.awareness
            .as_ref()
            .filter(|_| client.can(Scope::Awareness))
    }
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
    cfg.hosts.iter().any(|host| has(&[&intent::words(host)]))
        || app.sessions().is_some_and(|view| {
            view.agents.iter().any(|a| {
                cfg.hosts.contains(&a.host)
                    && [&a.project, &a.tab, &a.task]
                        .into_iter()
                        .any(|label| !label.is_empty() && has(&[&intent::words(label)]))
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
