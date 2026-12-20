use super::*;
use sqlx::sqlite::SqlitePoolOptions;
use std::slice::from_ref;

fn agent(state: &str) -> Agent {
    Agent {
        identity: Identity {
            peer: "desk".into(),
            daemon_id: "4001".into(),
            session_id: "9921".into(),
        },
        host: "desk".into(),
        project: "misc".into(),
        tab: "tools".into(),
        tab_id: "509".into(),
        task: "assistant-dev".into(),
        state: state.into(),
        harness: "codex".into(),
        round_end: None,
    }
}

async fn fixture() -> (SqlitePool, Watches) {
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../schema.sql"))
        .execute(&db)
        .await
        .unwrap();
    let (_, feed) = watch::channel(None);
    let watches = Watches::start(&db, feed).await.unwrap();
    (db, watches)
}

async fn register(w: &Watches, owner: &str) -> String {
    let active = agent("working");
    w.register(owner, &active, from_ref(&active)).await.unwrap()
}

#[tokio::test]
async fn ownership_persistence_and_validation() {
    let (db, w) = fixture().await;
    let active = agent("working");
    assert!(w.watch("a", &active).await.is_err());
    assert!(w.register("a", &active, &[]).await.is_err());
    for invalid in ["blocked", "idle", "unknown", "exited"] {
        let candidate = agent(invalid);
        assert!(
            w.register("a", &candidate, from_ref(&candidate))
                .await
                .is_err()
        );
    }
    let id = register(&w, "a").await;
    assert_eq!(register(&w, "a").await, id);
    assert_ne!(register(&w, "b").await, id);
    let list = w.list("a").await.unwrap();
    assert_eq!(list["watches"].as_array().unwrap().len(), 1);
    let first = &list["watches"][0];
    assert_eq!(first["watch_id"], id);
    assert_eq!(first["state"], "watching");
    for private in ["owner", "identity", "session_id", "daemon_id", "tab_id"] {
        assert!(first.get(private).is_none());
    }
    assert!(!w.ack("a", &id).await.unwrap());
    assert!(!w.cancel("b", &id).await.unwrap());
    assert!(w.cancel("a", &id).await.unwrap());
    drop(w);
    let (_, rx) = watch::channel(None);
    sqlx::raw_sql(include_str!("../schema.sql"))
        .execute(&db)
        .await
        .unwrap();
    let w = Watches::start(&db, rx).await.unwrap();
    assert_eq!(w.list("a").await.unwrap()["watches"], json!([]));
    assert_eq!(
        w.list("b").await.unwrap()["watches"][0]["state"],
        "watching"
    );
}

#[tokio::test]
async fn stable_idle_then_single_acknowledgement() {
    let (db, w) = fixture().await;
    let id = register(&w, "a").await;
    let mut tracker = Tracker::default();
    let start = Instant::now();
    for (sec, state) in [
        (0, "idle"),
        (1, "working"),
        (2, "idle"),
        (5, "unknown"),
        (7, "idle"),
        (33, "idle"),
        (37, "idle"),
        (40, "idle"),
        (43, "blocked"),
    ] {
        tracker
            .observe(&db, &[agent(state)], start + Duration::from_secs(sec))
            .await
            .unwrap();
        let list = w.list("a").await.unwrap();
        assert_eq!(list["pending"], i64::from(sec >= 40));
    }
    let list = w.list("a").await.unwrap();
    assert_eq!(list["watches"][0]["outcome"], "idle");
    assert!(list["text"].as_str().unwrap().contains("became idle"));
    assert!(!w.cancel("a", &id).await.unwrap());
    assert!(!w.ack("b", &id).await.unwrap());
    assert!(w.ack("a", &id).await.unwrap());
    assert!(!w.ack("a", &id).await.unwrap());
    assert_eq!(w.list("a").await.unwrap()["pending"], 0);
}

#[tokio::test]
async fn exact_session_and_daemon_only() {
    let (db, w) = fixture().await;
    let mut t = Tracker::default();
    let at = Instant::now();
    register(&w, "a").await;
    let mut other = agent("blocked");
    other.identity.session_id = "101".into();
    let mut peer = agent("exited");
    peer.identity.peer = "peer".into();
    t.observe(&db, &[other, peer], at).await.unwrap();
    t.observe(&db, &[], at).await.unwrap();
    assert_eq!(w.list("a").await.unwrap()["pending"], 0);
    let mut reused = agent("idle");
    reused.identity.daemon_id = "7777".into();
    t.observe(&db, &[reused], at).await.unwrap();
    assert_eq!(
        w.list("a").await.unwrap()["watches"][0]["outcome"],
        "interrupted"
    );
    for outcome in ["blocked", "exited"] {
        register(&w, outcome).await;
        t.observe(&db, &[agent(outcome)], at).await.unwrap();
        assert_eq!(
            w.list(outcome).await.unwrap()["watches"][0]["outcome"],
            outcome
        );
    }
}

#[tokio::test]
async fn capacity_and_retention() {
    let (db, w) = fixture().await;
    for i in 1..=25 {
        let mut candidate = agent("working");
        candidate.identity.session_id = i.to_string();
        let result = w.register("a", &candidate, from_ref(&candidate)).await;
        assert_eq!(result.is_ok(), i <= 24);
    }
    let mut active = agent("working");
    active.identity.session_id = "2".into();
    assert!(w.register("a", &active, from_ref(&active)).await.is_ok());
    sqlx::query("UPDATE agent_watches SET created=unixepoch()-?")
        .bind(ACTIVE_SECONDS)
        .execute(&db)
        .await
        .unwrap();
    expire(&db).await.unwrap();
    let pending = w.list("a").await.unwrap();
    assert_eq!(pending["pending"], 24);
    assert_eq!(pending["watches"][0]["outcome"], "expired");
    sqlx::query("UPDATE agent_watches SET finished=unixepoch()-?")
        .bind(RETAIN_SECONDS)
        .execute(&db)
        .await
        .unwrap();
    expire(&db).await.unwrap();
    assert_eq!(w.list("a").await.unwrap()["watches"], json!([]));
}

#[tokio::test]
async fn exact_round_outcome_and_interruption() {
    let (db, w) = fixture().await;
    let mut t = Tracker::default();
    for outcome in ["ended", "completed", "failed", "cancelled", "interrupted"] {
        let mut a = agent("working");
        a.identity.session_id = "44/opaque/2".into();
        let id = w.register("a", &a, from_ref(&a)).await.unwrap();
        a.state = "idle".into();
        if outcome == "interrupted" {
            a.identity.session_id = "44/opaque/3".into();
            a.round_end = Some("completed".into());
        } else {
            a.round_end = Some(outcome.into());
        }
        t.observe(&db, &[a], Instant::now()).await.unwrap();
        let view = w.list("a").await.unwrap();
        assert_eq!(view["watches"][0]["outcome"], outcome);
        assert!(w.ack("a", &id).await.unwrap());
    }
}

#[tokio::test]
async fn stale_member_rolls_back_whole_group() {
    let (_, w) = fixture().await;
    let first = agent("working");
    let mut second = first.clone();
    second.identity.session_id = "other".into();
    let selected = [first.clone(), second.clone()];
    second.state = "idle".into();
    assert!(
        w.insert_all("a", &selected, &[first, second])
            .await
            .is_err()
    );
    assert_eq!(w.list("a").await.unwrap()["watches"], json!([]));
}

#[tokio::test]
async fn silent_owner_briefing_and_ack() {
    let (db, w) = fixture().await;
    let id = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO daily_briefings(day,id,body) VALUES('2026-12-20',?,'Morning update')")
        .bind(&id)
        .execute(&db)
        .await
        .unwrap();
    assert!(w.pending("owner").await.unwrap());
    assert!(!w.pending("visitor").await.unwrap());
    assert!(!w.ack("visitor", &id).await.unwrap());
    assert_eq!(w.list("owner").await.unwrap()["text"], "Morning update");
    assert!(w.ack("owner", &id).await.unwrap());
    assert!(!w.ack("owner", &id).await.unwrap());
    assert!(!w.pending("owner").await.unwrap());
}
