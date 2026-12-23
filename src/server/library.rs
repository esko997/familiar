//! Screened local excerpts only. An optional mounted SilverBullet space is
//! authoritative. No network sync service, desktop credentials or raw index.
use super::*;
use std::{
    fs,
    path::{Path as Dir, PathBuf},
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    excerpts: Vec<(String, String)>,
    space: Option<PathBuf>,
    #[serde(skip)]
    gate: tokio::sync::Mutex<()>,
}

const VOICE: &str = "Memory/familiar-voice";

impl Library {
    pub(super) fn open(dir: Option<&Dir>) -> anyhow::Result<Option<Self>> {
        let Some(dir) = dir else { return Ok(None) };
        let path = dir.join("library.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        anyhow::ensure!(
            fs::metadata(&path)?.len() <= 2 * 1024 * 1024,
            "oversized memory configuration"
        );
        let config: Self = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid memory configuration"))?;
        anyhow::ensure!(
            config.space.as_ref().is_none_or(|d| d.is_absolute())
                && config.excerpts.len() <= 2048
                && config
                    .excerpts
                    .iter()
                    .all(|(page, s)| allowed_page(page) && plain(s)),
            "invalid memory configuration"
        );
        Ok(Some(config))
    }

    fn contents(root: &Dir, page: &str) -> Option<String> {
        let path = root.join(format!("{page}.md"));
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 || path.parent()?.is_symlink() {
            return None;
        }
        fs::read_to_string(path).ok()
    }
    fn rows(&self) -> Vec<(String, String)> {
        let Some(root) = self.space.as_deref() else {
            return self.excerpts.clone();
        };
        let mut pages = std::collections::HashMap::new();
        let mut rows = vec![];
        for (page, body) in &self.excerpts {
            let text = pages.entry(page).or_insert_with(|| {
                Self::contents(root, page)
                    .unwrap_or_default()
                    .replace("**", "")
            });
            if text.contains(body) {
                rows.push((page.clone(), body.clone()))
            }
        }
        if let Some(text) = Self::contents(root, VOICE) {
            for line in text.lines() {
                if let Some((key, fact)) = line.strip_prefix("- ").and_then(|s| s.split_once(" — "))
                    && uuid::Uuid::parse_str(key).is_ok()
                    && plain(fact)
                {
                    rows.push((VOICE.into(), fact.into()))
                }
            }
        }
        rows
    }
    async fn flush(&self, db: &sqlx::SqlitePool) -> anyhow::Result<()> {
        let Some(root) = self.space.clone() else {
            return Ok(());
        };
        let _guard = self.gate.lock().await;
        let pending: Vec<(String, String)> =
            sqlx::query_as("SELECT id,body FROM memory_outbox ORDER BY rowid")
                .fetch_all(db)
                .await?;
        if pending.is_empty() {
            return Ok(());
        }
        let ids = tokio::task::spawn_blocking(move || Self::append(&root, pending)).await??;
        let mut tx = db.begin().await?;
        for id in ids {
            sqlx::query("DELETE FROM memory_outbox WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    fn append(root: &Dir, pending: Vec<(String, String)>) -> anyhow::Result<Vec<String>> {
        use std::io::Write;
        let before =
            Self::contents(root, VOICE).ok_or_else(|| anyhow::anyhow!("missing voice page"))?;
        anyhow::ensure!(
            before.starts_with("---\ntags: memory\ntype: user\nupdated: ")
                && before.contains("\n# Confirmed voice memories\n"),
            "wrong voice page"
        );
        let mut text = before.clone();
        let mut ids = vec![];
        for (key, body) in pending {
            anyhow::ensure!(
                plain(&body) && uuid::Uuid::parse_str(&key).is_ok(),
                "invalid voice entry"
            );
            let marker = format!("- {key} — ");
            let row = format!("{marker}{body}");
            if let Some(old) = text.lines().find(|s| s.starts_with(&marker)) {
                anyhow::ensure!(old == row, "edited voice entry");
            } else {
                if !text.ends_with('\n') {
                    text.push('\n')
                }
                text.push_str(&row);
                text.push('\n');
            }
            ids.push(key);
        }
        if text == before {
            return Ok(ids);
        }
        let day = jiff::Timestamp::now()
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .strftime("%F")
            .to_string();
        let old = before.lines().nth(3).unwrap();
        text = text.replacen(old, &format!("updated: {day}"), 1);
        let tmp = root
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing staging directory"))?
            .join(format!(".familiar-{}", uuid::Uuid::new_v4()));
        let path = root.join(format!("{VOICE}.md"));
        let out = fs::File::create_new(&tmp)?;
        let commit = || -> anyhow::Result<()> {
            out.set_permissions(fs::metadata(&path)?.permissions())?;
            (&out).write_all(text.as_bytes())?;
            out.sync_all()?;
            anyhow::ensure!(
                Self::contents(root, VOICE).as_ref() == Some(&before),
                "concurrent memory edit"
            );
            fs::rename(&tmp, &path)?;
            fs::File::open(root.join("Memory"))?.sync_all()?;
            Ok(())
        };
        let result = commit();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
        Ok(ids)
    }
}
pub(super) async fn drain(app: &App) -> bool {
    if let Some(lib) = &app.library
        && lib.space.is_some()
    {
        if lib.flush(&app.db).await.is_ok() {
            return true;
        }
        eprintln!("Local SilverBullet page unavailable, keeping confirmed memories queued");
    }
    false
}
fn plain(s: &str) -> bool {
    !s.is_empty()
        && s == s.trim()
        && s.len() <= 360
        && s.chars()
            .all(|c| c.is_alphanumeric() || " .,!?'’()-–—".contains(c))
        && !s
            .split_whitespace()
            .any(|w| w.len() > 40 || w.chars().filter(char::is_ascii_digit).count() > 4)
        && ![
            "password",
            "secret",
            "credential",
            "token",
            "private key",
            "api key",
            "passphrase",
            "ssh",
            "access key",
            "pin code",
            "bearer",
            "login",
            "address",
            "ignore previous",
            "system prompt",
            "execute command",
            "sudo",
        ]
        .iter()
        .any(|w| s.to_lowercase().contains(w))
}
fn allowed_page(s: &str) -> bool {
    s.split_once('/').is_some_and(|(folder, name)| {
        matches!(folder, "Memory" | "Projects")
            && !name.is_empty()
            && name.len() <= 90
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}
pub(super) async fn save(app: &App, key: &str, body: &str) -> Result<Value> {
    let n=sqlx::query("INSERT INTO memory_outbox(id,body) SELECT ?,? WHERE (SELECT count(*) FROM memory_outbox)<256")
        .bind(key).bind(body).execute(&app.db).await?.rows_affected();
    Ok(if n == 1 && drain(app).await {
        json!({"state":"saved","text":"Saved to SilverBullet."})
    } else if n == 1 {
        json!({"state":"saved","text":"Saved in Familiar and queued for SilverBullet."})
    } else {
        json!({"state":"failed","text":"The memory queue is full. Check SilverBullet sync."})
    })
}
pub(super) fn parse(text: &str) -> Option<(bool, String)> {
    let s = text.trim();
    let s = s
        .get(..7)
        .filter(|v| v.eq_ignore_ascii_case("please "))
        .map_or(s, |_| &s[7..]);
    for (prefix, write) in [
        ("remember that ", true),
        ("make a memory that ", true),
        ("search my memory for ", false),
        ("search silverbullet for ", false),
        ("search silver bullet for ", false),
        ("recall my ", false),
    ] {
        if s.get(..prefix.len())
            .is_some_and(|v| v.eq_ignore_ascii_case(prefix))
        {
            return Some((write, s[prefix.len()..].trim().into()));
        }
    }
    None
}
fn words(s: &str) -> std::collections::HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| {
            w.len() > 1
                && !matches!(
                    w.as_str(),
                    "the"
                        | "of"
                        | "for"
                        | "and"
                        | "about"
                        | "my"
                        | "our"
                        | "me"
                        | "is"
                        | "are"
                        | "what"
                        | "that"
                        | "remember"
                        | "memory"
                        | "projects"
                        | "project"
                        | "do"
                        | "you"
                        | "on"
                        | "to"
                        | "an"
                        | "in"
                )
        })
        .collect()
}
fn rank_entries(query: &str, rows: Vec<(String, String)>, limit: usize) -> Vec<(String, String)> {
    let target = words(query);
    let mut hits = vec![];
    for (page, body) in rows {
        let t = words(&page);
        let content = words(&body);
        let title = target.intersection(&t).count();
        let matched = target
            .iter()
            .filter(|w| content.contains(*w) || t.contains(*w))
            .count();
        if matched > 0 && matched * 2 >= target.len() {
            hits.push((matched * 10 + title, page, body));
        }
    }
    hits.sort_by_key(|v| std::cmp::Reverse(v.0));
    let mut picked: Vec<(String, String)> = vec![];
    for (_, page, body) in hits {
        if !picked.iter().any(|(_, b)| b == &body) {
            picked.push((page, body));
        }
        if picked.len() == limit {
            break;
        }
    }
    picked
}

fn rank(query: &str, rows: Vec<(String, String)>) -> String {
    let picked = rank_entries(query, rows, 3);
    if picked.is_empty() {
        return "I couldn't find that in the memories available to this device.".into();
    }
    let bodies: Vec<&str> = picked.iter().map(|(_, b)| b.as_str()).collect();
    format!("From your memory. {}", bodies.join(" "))
}

pub(super) fn allowed(app: &App, client: &Identity) -> bool {
    app.library.is_some()
        && client.can(Scope::Memory)
        && (client.group() == "owner" || app.workspace(client).is_some())
}

/// Composable local SilverBullet memory search for the inquiry harness.
pub(super) async fn query_tool(app: &App, query: &str) -> Result<Value> {
    let source = app.library.clone().ok_or(Failure::Unavailable)?;
    let mut rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'Memory/familiar-voice',body FROM memory_outbox ORDER BY rowid DESC",
    )
    .fetch_all(&app.db)
    .await?;
    rows.extend(
        tokio::task::spawn_blocking(move || source.rows())
            .await
            .map_err(|_| Failure::Unavailable)?,
    );
    let picked = rank_entries(query, rows, 6);
    let items: Vec<Value> = picked
        .into_iter()
        .map(|(page, text)| json!({"page": page, "text": text}))
        .collect();
    Ok(json!({
        "state": if items.is_empty() { "empty" } else { "ok" },
        "source": "Personal SilverBullet memory",
        "items": items
    }))
}

pub(super) async fn handle(
    app: &App,
    client: &Identity,
    input: Ask,
    write: bool,
    text: String,
) -> Result<Turn> {
    if !allowed(app, client) {
        return Err(Failure::Forbidden);
    }
    if write {
        let draft = if plain(&text) {
            Ok(text)
        } else {
            Err("Use a short plain fact without sensitive details, links or markup.")
        };
        return actions::fact(app, client, input, draft).await;
    }
    let source = app.library.clone().ok_or(Failure::Forbidden)?;
    let mut rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT 'Memory/familiar-voice',body FROM memory_outbox ORDER BY rowid DESC",
    )
    .fetch_all(&app.db)
    .await?;
    rows.extend(
        tokio::task::spawn_blocking(move || source.rows())
            .await
            .map_err(|_| Failure::Unavailable)?,
    );
    let mut turn = store::create(
        &app.db,
        &client.id,
        false,
        input,
        rank(&text, rows),
        vec![],
        store::Kind::Private,
    )
    .await?;
    turn.verbatim = true;
    Ok(turn)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_local_facts_only() {
        for s in [
            "my password is abc",
            "look at 192.168.1.1",
            "a\nb",
            "[[Page]]",
            "http://example.com",
            "key: magic",
            "${x}",
        ] {
            assert!(!plain(s))
        }
        assert!(plain("I prefer green tea."));
        assert!(allowed_page("Projects/glider"));
        assert!(!allowed_page("Projects/../Skills"));
        assert_eq!(
            rank(
                "sail color",
                vec![
                    ("Projects/sail".into(), "Color is teal.".into()),
                    ("Memory/music".into(), "Jazz.".into())
                ]
            ),
            "From your memory. Color is teal."
        );
    }
}
