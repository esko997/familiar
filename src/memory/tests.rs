use super::*;

async fn db() -> SqlitePool {
    let db = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    db
}

async fn propose(db: &SqlitePool, request: &str) -> Result<Prepared, Problem> {
    prepare(db, "shared", parse(request).unwrap()).await
}
async fn draft(db: &SqlitePool, request: &str) -> Draft {
    let Prepared::Write(draft) = propose(db, request).await.unwrap() else {
        panic!("expected a review")
    };
    draft
}
async fn read(db: &SqlitePool, request: &str) -> String {
    let Prepared::Read(result) = propose(db, request).await.unwrap() else {
        panic!("expected a reading")
    };
    result
}

#[test]
fn discussion_and_ordinary_notes_stay_separate() {
    for s in [
        "How can I remember a project?",
        "Don't forget project Orchid.",
        "Forget it",
        "“Remember for project Orchid that hello”",
        "List my Side2 projects",
        "Append to the Switchyard note Hill saying Handoff to DevOps",
    ] {
        assert!(parse(s).is_none(), "{s}");
    }
}

#[tokio::test]
async fn reviewed_entries_are_scoped_separate_and_attributed() {
    let db = db().await;
    let first = "Remember for project Orchid that The new board is $FOOBAR.";
    let second = "Please save a handoff for Orchid saying Check GPIO 5, then reboot.";
    let memo = draft(&db, first).await;
    assert!(memo.review().contains("The new board is $FOOBAR."));
    assert!(matches!(
        propose(&db, "What do you remember about Orchid?").await,
        Err(Problem::Missing)
    ));
    assert!(execute(&db, "other", "speaker", &memo).await.is_err());
    execute(&db, "shared", "speaker", &memo).await.unwrap();
    let handoff = draft(&db, second).await;
    execute(&db, "shared", "workstation", &handoff)
        .await
        .unwrap();
    migrate(&db).await.unwrap();
    assert_eq!(
        read(&db, "What do you remember about orchid?").await,
        "The new board is $FOOBAR."
    );
    assert_eq!(
        read(&db, "Read the handoff for ORCHID").await,
        "Check GPIO 5, then reboot."
    );
    let owners: (String, String) = sqlx::query_as("SELECT memo_by,handoff_by FROM project_memory")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(owners, ("speaker".to_owned(), "workstation".to_owned()));
    assert!(read(&db, "List my saved projects").await.contains("Orchid"));
    assert!(matches!(
        prepare(&db, "other", parse("Read the handoff for Orchid").unwrap()).await,
        Err(Problem::Missing)
    ));
    let export = propose(
        &db,
        "Append the Orchid handoff to the Switchyard note Lilac.",
    )
    .await
    .unwrap();
    assert!(
        matches!(export,Prepared::Append(notes::Intent::Append{target,content}) if target=="Lilac" && content=="Check GPIO 5, then reboot.")
    );
}

#[tokio::test]
async fn stale_reviews_never_restore_or_overwrite() {
    let db = db().await;
    let request = "Remember for project Quiet Hours that Music starts at noon.";
    let original = draft(&db, request).await;
    let save = async |d: Draft| execute(&db, "shared", "speaker", &d).await;
    save(original.clone()).await.unwrap();
    assert!(matches!(save(original).await, Err(Problem::Changed)));
    let replace = draft(&db, "Remember for project Quiet Hours that Play the radio.").await;
    assert!(
        replace
            .review()
            .starts_with("Replace memory for Quiet Hours")
    );
    let forget = draft(&db, "Forget project Quiet Hours.").await;
    save(replace.clone()).await.unwrap();
    assert!(matches!(save(forget).await, Err(Problem::Changed)));
    save(draft(&db, "Forget project Quiet Hours").await)
        .await
        .unwrap();
    assert!(matches!(
        propose(&db, "Read the memory for Quiet Hours").await,
        Err(Problem::Missing)
    ));
    save(draft(&db, request).await).await.unwrap();
    assert!(matches!(save(replace).await, Err(Problem::Changed)));
}

#[tokio::test]
async fn no_silent_eviction_or_truncation() {
    let db = db().await;
    for invalid in [
        "Save a handoff for Orchid",
        "Remember for project ! that x",
        "Save a handoff for Test saying first\nsecond",
        &format!(
            "Remember for project ABC that {}",
            "é".repeat(BODY_BYTES / 2 + 1)
        ),
    ] {
        assert!(matches!(propose(&db, invalid).await, Err(Problem::Invalid)));
    }
    let pending = draft(&db, "Save a handoff for Extra saying 99").await;
    for n in 0..PROJECTS {
        let draft = draft(&db, &format!("Save a handoff for Example {n} saying {n}")).await;
        execute(&db, "shared", "desk", &draft).await.unwrap();
    }
    assert!(matches!(
        execute(&db, "shared", "desk", &pending).await,
        Err(Problem::Changed)
    ));
    assert!(matches!(
        propose(&db, "Save a handoff for Extra saying 99").await,
        Err(Problem::Full)
    ));
    assert_eq!(read(&db, "Read the handoff for Example 0").await, "0");
}
