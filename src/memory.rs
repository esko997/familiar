//! A small notebook per explicitly configured group. Only reviewed dictation
//! is saved. No transcript ingestion, model retrieval or background writes.
#[cfg(test)]
mod tests;

use crate::notes;
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

// Bound a spoken listing and leave room for the action and project in review.
const PROJECTS: i64 = 16;
const NAME_BYTES: usize = 32;
const BODY_BYTES: usize = 320;

pub enum Intent {
    List,
    Read {
        project: String,
        handoff: bool,
    },
    Write {
        project: String,
        handoff: bool,
        body: String,
    },
    Append {
        project: String,
        target: String,
    },
    Forget(String),
    Invalid,
}

pub enum Prepared {
    Read(String),
    Write(Draft),
    Append(notes::Intent),
}

#[derive(Debug)]
pub enum Problem {
    Invalid,
    Missing,
    Full,
    Changed,
    Storage,
}
impl Problem {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "Use a short project name and one short passage of dictation.",
            Self::Missing => "No matching entry. Try asking me to list your saved projects.",
            Self::Full => "You have 16 saved projects. Forget one before adding another.",
            Self::Changed => "The saved project changed. Please review it again.",
            Self::Storage => "I couldn't verify the saved project. Please check it again.",
        }
    }
}
impl From<sqlx::Error> for Problem {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

fn strip<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| {
        let (start, rest) = s.split_at_checked(prefix.len())?;
        (start.eq_ignore_ascii_case(prefix)
            && (rest.is_empty() || rest.starts_with([' ', ',', ':', '.', '?'])))
        .then(|| rest.trim_start_matches([' ', ',', ':']))
    })
}

fn bare(s: &str) -> &str {
    s.trim_end_matches(['?', '.', '!']).trim()
}

// Split at the first cue only, preserving case and punctuation in the body.
fn dictate(s: &str, handoff: bool) -> Intent {
    for (i, ch) in s.char_indices() {
        let rest = &s[i + ch.len_utf8()..];
        let body = if matches!(ch, ',' | ':') {
            let rest = rest.trim_start();
            strip(rest, &["saying", "that"]).unwrap_or(rest)
        } else if ch == ' ' {
            let Some(body) = strip(rest, &["saying", "that"]) else {
                continue;
            };
            body
        } else {
            continue;
        };
        return Intent::Write {
            project: s[..i].trim().into(),
            handoff,
            body: body.trim().into(),
        };
    }
    Intent::Invalid
}

/// Malformed commands in this namespace must stay out of normal chat.
pub fn parse(text: &str) -> Option<Intent> {
    let mut s = text.trim();
    for opts in [
        &["hey familiar", "familiar"][..],
        &["please"],
        &["can you", "could you", "would you"],
        &["please"],
    ] {
        s = strip(s, opts).unwrap_or(s);
    }
    if [
        "list my saved projects",
        "list saved projects",
        "list my project memories",
        "which projects do you remember",
        "what projects do you remember",
    ]
    .iter()
    .any(|q| bare(s).eq_ignore_ascii_case(q))
    {
        return Some(Intent::List);
    }
    if let Some(rest) = strip(s, &["remember for project", "remember for the project"]) {
        return Some(dictate(rest, false));
    }
    if let Some(rest) = strip(
        s,
        &[
            "save a handoff for",
            "save the handoff for",
            "save a hand off for",
            "save handoff for",
        ],
    ) {
        return Some(dictate(strip(rest, &["project"]).unwrap_or(rest), true));
    }
    for (prefixes, handoff) in [
        (
            &["what do you remember about", "read the memory for"][..],
            false,
        ),
        (
            &[
                "read the handoff for",
                "read the hand off for",
                "read my handoff for",
                "read handoff for",
            ][..],
            true,
        ),
    ] {
        if let Some(rest) = strip(s, prefixes) {
            let project = bare(strip(rest, &["project"]).unwrap_or(rest));
            return Some(Intent::Read {
                project: project.into(),
                handoff,
            });
        }
    }
    if let Some(rest) = strip(s, &["forget project", "forget the project"]) {
        return Some(Intent::Forget(bare(rest).into()));
    }
    if let Some(rest) = strip(s, &["append the", "append my", "append"]) {
        let lower = rest.to_ascii_lowercase();
        if lower.starts_with("to ") {
            return None;
        }
        if let Some(i) = lower
            .find(" handoff to ")
            .or_else(|| lower.find(" hand off to "))
        {
            let dest = strip(rest[i..].trim_start(), &["handoff to", "hand off to"])?;
            let dest = strip(dest, &["the"]).unwrap_or(dest);
            return Some(
                match strip(dest, &["switchyard note", "switch yard note"]) {
                    Some(target) if !bare(target).is_empty() => Intent::Append {
                        project: rest[..i].trim().into(),
                        target: bare(target).into(),
                    },
                    _ => Intent::Invalid,
                },
            );
        }
    }
    None
}

#[derive(Clone)]
pub struct Draft {
    group: String,
    project: String,
    version: Option<String>,
    action: &'static str,
    change: Change,
}
#[derive(Clone)]
enum Change {
    Memory(String),
    Handoff(String),
    Forget,
}
impl Draft {
    pub fn summary(&self) -> String {
        format!(
            "{} {}. Please review before confirming.",
            self.action, self.project
        )
    }
    pub fn review(&self) -> String {
        let heading = format!("{} {}", self.action, self.project);
        match &self.change {
            Change::Memory(body) | Change::Handoff(body) => format!("{heading}\n\n{body}"),
            Change::Forget => {
                format!("{heading}\n\nRemove the saved memory and handoff for this group.")
            }
        }
    }
}

pub async fn migrate(db: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS project_memory (
        group_id TEXT NOT NULL,
        project_key TEXT NOT NULL,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        memo TEXT, memo_by TEXT,
        handoff TEXT, handoff_by TEXT,
        PRIMARY KEY(group_id, project_key),
        CHECK(memo IS NOT NULL OR handoff IS NOT NULL)
    )",
    )
    .execute(db)
    .await?;
    Ok(())
}

fn project_name(project: &str) -> Result<String, Problem> {
    // Exact names only. A close match should never overwrite a different project.
    if !project.chars().any(char::is_alphanumeric)
        || !project
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-".contains(c))
    {
        return Err(Problem::Invalid);
    }
    let name = project.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.len() > NAME_BYTES || name.ends_with('.') {
        return Err(Problem::Invalid);
    }
    Ok(name)
}

pub async fn prepare(db: &SqlitePool, group: &str, intent: Intent) -> Result<Prepared, Problem> {
    if group.is_empty() {
        return Err(Problem::Invalid);
    }
    let requested = match &intent {
        Intent::List => {
            let names: Vec<String> = sqlx::query_scalar(
                "SELECT name FROM project_memory WHERE group_id=? ORDER BY project_key LIMIT ?",
            )
            .bind(group)
            .bind(PROJECTS)
            .fetch_all(db)
            .await?;
            return Ok(Prepared::Read(if names.is_empty() {
                "You have no saved projects.".into()
            } else {
                format!("Your saved projects are {}.", names.join(", "))
            }));
        }
        Intent::Invalid => return Err(Problem::Invalid),
        Intent::Forget(project)
        | Intent::Append { project, .. }
        | Intent::Read { project, .. }
        | Intent::Write { project, .. } => project_name(project)?,
    };
    let row = sqlx::query(
        "SELECT name,version,memo,handoff FROM project_memory WHERE group_id=? AND project_key=?",
    )
    .bind(group)
    .bind(requested.to_lowercase())
    .fetch_optional(db)
    .await?;
    let field = |name: &str| -> Result<Option<String>, Problem> {
        match &row {
            Some(r) => Ok(r.try_get(name)?),
            None => Ok(None),
        }
    };
    let read = |name: &str| -> Result<String, Problem> { field(name)?.ok_or(Problem::Missing) };
    let (action, change) = match intent {
        Intent::Read { handoff, .. } => {
            return Ok(Prepared::Read(read(if handoff {
                "handoff"
            } else {
                "memo"
            })?));
        }
        // Export a frozen copy for the ordinary Notes review flow. The router
        // must also check Notes permission. Nothing is sent by this module.
        Intent::Append { target, .. } => {
            return Ok(Prepared::Append(notes::Intent::Append {
                target,
                content: read("handoff")?,
            }));
        }
        Intent::Forget(_) if row.is_none() => return Err(Problem::Missing),
        Intent::Forget(_) => ("Forget project", Change::Forget),
        Intent::Write { body, handoff, .. } => {
            if !body.chars().any(char::is_alphanumeric)
                || body.len() > BODY_BYTES
                || body
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            {
                return Err(Problem::Invalid);
            }
            if row.is_none() {
                let count: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM project_memory WHERE group_id=?")
                        .bind(group)
                        .fetch_one(db)
                        .await?;
                if count >= PROJECTS {
                    return Err(Problem::Full);
                }
            }
            if handoff {
                let action = if field("handoff")?.is_some() {
                    "Replace handoff for"
                } else {
                    "Save handoff for"
                };
                (action, Change::Handoff(body))
            } else {
                let action = if field("memo")?.is_some() {
                    "Replace memory for"
                } else {
                    "Save memory for"
                };
                (action, Change::Memory(body))
            }
        }
        Intent::List | Intent::Invalid => return Err(Problem::Invalid),
    };
    let (project, version) = match row {
        Some(r) => (r.try_get("name")?, Some(r.try_get("version")?)),
        None => (requested, None),
    };
    Ok(Prepared::Write(Draft {
        group: group.to_owned(),
        project,
        version,
        action,
        change,
    }))
}

/// One atomic statement per write. A random revision changes on every edit
/// and recreation, so a review cannot outlive a forget/recreate sequence.
pub async fn execute(
    db: &SqlitePool,
    group: &str,
    owner: &str,
    draft: &Draft,
) -> Result<Value, Problem> {
    if group != draft.group || owner.is_empty() {
        return Err(Problem::Invalid);
    }
    let key = draft.project.to_lowercase();
    let rev = Uuid::new_v4().to_string();
    let (memo, handoff) = match &draft.change {
        Change::Memory(text) => (Some(text), None),
        Change::Handoff(text) => (None, Some(text)),
        Change::Forget => (None, None),
    };
    let result = match (&draft.change, &draft.version) {
        (Change::Forget, Some(version)) => {
            sqlx::query(
                "DELETE FROM project_memory WHERE group_id=? AND project_key=? AND version=?",
            )
            .bind(group)
            .bind(key)
            .bind(version)
            .execute(db)
            .await?
        }
        (_, Some(version)) => {
            sqlx::query(
                "UPDATE project_memory SET version=?,
             memo=coalesce(?,memo), memo_by=coalesce(?,memo_by),
             handoff=coalesce(?,handoff), handoff_by=coalesce(?,handoff_by)
             WHERE group_id=? AND project_key=? AND version=?",
            )
            .bind(rev)
            .bind(memo)
            .bind(memo.map(|_| owner))
            .bind(handoff)
            .bind(handoff.map(|_| owner))
            .bind(group)
            .bind(key)
            .bind(version)
            .execute(db)
            .await?
        }
        (_, None) => {
            sqlx::query(
                "INSERT INTO project_memory
             (group_id,project_key,name,version,memo,memo_by,handoff,handoff_by)
             SELECT ?,?,?,?,?,?,?,?
             WHERE (SELECT count(*) FROM project_memory WHERE group_id=?) < ?
             ON CONFLICT(group_id,project_key) DO NOTHING",
            )
            .bind(group)
            .bind(key)
            .bind(&draft.project)
            .bind(rev)
            .bind(memo)
            .bind(memo.map(|_| owner))
            .bind(handoff)
            .bind(handoff.map(|_| owner))
            .bind(group)
            .bind(PROJECTS)
            .execute(db)
            .await?
        }
    };
    if result.rows_affected() != 1 {
        return Err(Problem::Changed);
    }
    let (state, text) = match draft.change {
        Change::Memory(_) => ("saved", "Project memory saved."),
        Change::Handoff(_) => ("saved", "Project handoff saved."),
        Change::Forget => ("forgotten", "Project memory and handoff removed."),
    };
    Ok(json!({"state":state,"text":text}))
}
