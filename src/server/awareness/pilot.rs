//! Store a trial in a separate file so its private records can be reviewed or
//! removed without restoring an older copy of chat. The ordinary private turn
//! placeholder and the work reference must still commit together.
use super::*;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

pub(super) async fn open(history: &Path, until: i64) -> anyhow::Result<SqlitePool> {
    let history = history.canonicalize()?;
    let trial = history.with_file_name(format!("awareness-pilot-{until}.db"));
    ensure!(trial != history, "invalid trial file");
    #[cfg(unix)]
    {
        use std::fs::{OpenOptions, symlink_metadata};
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        if !trial.try_exists()? {
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&trial)?;
        }
        let meta = symlink_metadata(&trial)?;
        ensure!(
            meta.is_file() && meta.mode() & 0o077 == 0 && meta.nlink() == 1,
            "expected a private pilot database"
        );
    }
    let history = history
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("invalid history path"))?
        .to_owned();
    let pool = SqlitePoolOptions::new()
        .max_connections(2)
        .after_connect(move |conn, _| {
            let file = history.clone();
            Box::pin(async move {
                sqlx::query("ATTACH DATABASE ? AS history")
                    .bind(file)
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(
            SqliteConnectOptions::new()
                .filename(trial)
                .create_if_missing(true),
        )
        .await?;
    // SQLite's multi-file atomic commit requires rollback journals. Reject
    // a history file that would shadow chat tables in the trial, too.
    let journal: String = sqlx::query_scalar("PRAGMA history.journal_mode")
        .fetch_one(&pool)
        .await?;
    let mode: String = sqlx::query_scalar("PRAGMA main.journal_mode")
        .fetch_one(&pool)
        .await?;
    ensure!(
        journal == "delete" && mode == "delete",
        "pilot requires SQLite rollback journals"
    );
    let conflict: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master
        WHERE name IN ('turns','device_requests','private_turns'))",
    )
    .fetch_one(&pool)
    .await?;
    ensure!(!conflict, "expected a separate trial database");
    // SQLite foreign keys cannot cross database files. Focus is always
    // joined to a live turn on read and pruned after twenty minutes.
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS main.work_focus (
            turn_id TEXT PRIMARY KEY, refs TEXT NOT NULL,
            created INTEGER NOT NULL DEFAULT (unixepoch())
        );",
    )
    .execute(&pool)
    .await?;
    Ok(pool)
}
