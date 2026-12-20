//! The daily timer only writes a bell item. Speech is initiated by a turn.
//! Store the local calendar date, including after acknowledgement, so neither
//! wall-clock changes nor service restarts can produce a second notification.
use super::*;
use crate::observer::Snapshot;
use sqlx::SqlitePool;
use std::{path::Path as Dir, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    hour: u8,
    minute: u8,
}

pub(super) fn start(app: &Shared, dir: Option<&Dir>) -> anyhow::Result<()> {
    let Some(dir) = dir else { return Ok(()) };
    let path = dir.join("briefing.json");
    if !path.try_exists()? {
        return Ok(());
    }
    let schedule: Schedule = serde_json::from_slice(&std::fs::read(path)?)?;
    anyhow::ensure!(
        schedule.hour < 24 && schedule.minute < 60 && app.watches.is_some(),
        "invalid briefing schedule or missing Side2 observer"
    );
    let app = Arc::downgrade(app);
    tokio::spawn(async move {
        let mut delivered = String::new();
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Some(app) = app.upgrade() else { break };
            if let Some(day) = due(&schedule, jiff::Timestamp::now(), &app.upstream.zone)
                && day != delivered
            {
                let text = summary(&day, app.sessions().as_ref());
                match enqueue(&app.db, &day, &text).await {
                    Ok(()) => delivered = day,
                    Err(_) => eprintln!("Could not enqueue daily briefing"),
                }
            }
        }
    });
    Ok(())
}

fn due(s: &Schedule, now: jiff::Timestamp, zone: &jiff::tz::TimeZone) -> Option<String> {
    let local = now.to_zoned_datetime(zone.clone());
    let minute = i32::from(local.hour()) * 60 + i32::from(local.minute());
    let at = i32::from(s.hour) * 60 + i32::from(s.minute);
    (at..at + 60)
        .contains(&minute)
        .then(|| local.strftime("%F").to_string())
}

pub(super) fn summary(day: &str, view: Option<&Snapshot>) -> String {
    let mut text = format!("Morning briefing for {day}. ");
    let Some(view) = view else {
        return text + "I couldn't get a fresh Side2 update.";
    };
    let count = |state: &str| view.agents.iter().filter(|a| a.state == state).count();
    text.push_str(&format!(
        "Side2 reports {} connected hosts. {} working, {} idle, {} waiting for input.",
        view.hosts.len(),
        count("working"),
        count("idle"),
        count("blocked")
    ));
    let mut open = 0;
    for agent in view.agents.iter().filter(|a| a.state == "blocked").take(3) {
        let line = format!(" {} on {} needs attention.", agent.task, agent.host);
        if text.len() + line.len() > 380 {
            break;
        }
        text.push_str(&line);
        open += 1;
    }
    if open < count("blocked") {
        text.push_str(" Ask about the other waiting agents.")
    }
    text
}

async fn enqueue(db: &SqlitePool, day: &str, text: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("INSERT OR IGNORE INTO daily_briefings(day,id,body) VALUES(?,?,?)")
        .bind(day)
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(text)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM daily_briefings WHERE day<?")
        .bind(day)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) fn requested(text: &str) -> bool {
    let t = text
        .trim()
        .trim_end_matches(['.', '?', '!'])
        .to_ascii_lowercase();
    let t = t.strip_prefix("please ").unwrap_or(&t);
    matches!(
        t,
        "morning briefing"
            | "my morning briefing"
            | "give me my morning briefing"
            | "read my morning briefing"
            | "read my daily briefing"
            | "give me my daily briefing"
            | "what's in my morning briefing"
            | "read the morning briefing"
    )
}
pub(super) async fn speak(app: &App, client: &Identity, input: Ask) -> Result<Turn> {
    if !client.can(Scope::Agents) || client.group() != "owner" {
        return Err(Failure::Forbidden);
    }
    let today = jiff::Timestamp::now()
        .to_zoned_datetime(app.upstream.zone.clone())
        .strftime("%F")
        .to_string();
    let existing: Option<String> =
        sqlx::query_scalar("SELECT body FROM daily_briefings WHERE day=?")
            .bind(&today)
            .fetch_optional(&app.db)
            .await?;
    let text = existing.unwrap_or_else(|| summary(&today, app.sessions().as_ref()));
    store::create(
        &app.db,
        &client.id,
        false,
        input,
        text,
        vec![],
        store::Kind::Private,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eight_local_in_winter_and_summer() {
        let zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
        let s = Schedule { hour: 8, minute: 0 };
        for (instant, day) in [
            ("2026-12-20T12:59:59Z", None),
            ("2026-12-20T13:00:00Z", Some("2026-12-20")),
            ("2026-06-01T12:00:00Z", Some("2026-06-01")),
            ("2026-12-20T14:00:00Z", None),
        ] {
            assert_eq!(due(&s, instant.parse().unwrap(), &zone).as_deref(), day);
        }
    }
    #[tokio::test]
    async fn idempotent_private_inbox() {
        let db = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../schema.sql"))
            .execute(&db)
            .await
            .unwrap();
        enqueue(&db, "2026-12-20", "one").await.unwrap();
        enqueue(&db, "2026-12-20", "two").await.unwrap();
        let v: Vec<String> = sqlx::query_scalar("SELECT body FROM daily_briefings")
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(v, ["one"]);
        assert!(summary("today", None).contains("couldn't"));
    }
}
