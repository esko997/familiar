use crate::{
    Ask, Turn,
    search::Source,
    server::{Failure, Result},
};
use serde_json::{Value, json};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::path::Path;
use uuid::Uuid;

pub async fn open(file: &Path) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true);
    let db = SqlitePoolOptions::new()
        .max_connections(3)
        .connect_with(options)
        .await?;
    migrate(&db).await?;
    Ok(db)
}

async fn migrate(db: &SqlitePool) -> anyhow::Result<()> {
    let mut tx = db.begin().await?;
    // One row is a complete exchange. Never hold an SQLite transaction during inference.
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *tx)
        .await?;
    let cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('turns')")
        .fetch_all(&mut *tx)
        .await?;
    if !cols.iter().any(|col| col == "owner") {
        sqlx::raw_sql(
            "ALTER TABLE turns ADD COLUMN owner TEXT NOT NULL DEFAULT 'owner';
            ALTER TABLE turns ADD COLUMN is_status INTEGER NOT NULL DEFAULT 0;
            CREATE INDEX turns_owner ON turns(owner,seq);",
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub enum Kind {
    Chat,
    Image,
    Private,
    Work(String, Vec<String>),
    Resume(String),
}

fn fingerprint(text: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).to_vec()
}

fn retry_key(ask: &Ask) -> Vec<u8> {
    if let Some(id) = &ask.revise_id {
        fingerprint(&format!("edit\0{id}\0{}", ask.text))
    } else {
        fingerprint(&ask.text)
    }
}
pub async fn replay(db: &SqlitePool, owner: &str, agents: bool, ask: &Ask) -> Result<Option<Turn>> {
    let Some(key) = ask.request_id.as_ref() else {
        return Ok(None);
    };
    let row: Option<(String, String, String, String, bool)> = sqlx::query_as(
        "SELECT thread, id, prompt, answer, starts_thread FROM turns
        WHERE owner=? AND (is_status=0 OR ?) AND
        (request_key = ? OR id=(SELECT turn_id FROM device_requests WHERE owner=? AND request_key=?))",
    )
    .bind(owner).bind(agents).bind(key).bind(owner).bind(key)
    .fetch_optional(db)
    .await?;
    if let Some((thread, id, prompt, answer, starts)) = row {
        let digest: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT digest FROM private_turns WHERE turn_id=?")
                .bind(&id)
                .fetch_optional(db)
                .await?;
        let matches = match digest {
            Some(saved) => saved == retry_key(ask),
            None => ask.revise_id.is_none() && prompt == ask.text,
        };
        if !matches
            || starts != ask.conversation_id.is_none()
            || ask.conversation_id.as_ref().is_some_and(|s| *s != thread)
        {
            return Err(Failure::Conflict);
        }
        let stored: Option<String> =
            sqlx::query_scalar("SELECT payload FROM turn_sources WHERE turn_id=?")
                .bind(&id)
                .fetch_optional(db)
                .await?;
        let sources = stored
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| Failure::Database)?
            .unwrap_or_default();
        let image_id = sqlx::query_scalar("SELECT turn_id FROM image_jobs WHERE turn_id=?")
            .bind(&id)
            .fetch_optional(db)
            .await?;
        return Ok(Some(Turn {
            verbatim: false,
            editable: false,
            image_id,
            action_id: None,
            action_preview: None,
            sources,
            conversation_id: thread,
            turn_id: id,
            text: answer,
        }));
    }
    Ok(None)
}

pub async fn create(
    db: &SqlitePool,
    owner: &str,
    is_status: bool,
    ask: Ask,
    answer: String,
    sources: Vec<Source>,
    kind: Kind,
) -> Result<Turn> {
    let image = matches!(kind, Kind::Image);
    // Save only placeholders and a retry fingerprint for private interactions.
    let private = matches!(kind, Kind::Private | Kind::Resume(_) | Kind::Work(..));
    let key = ask.request_id.as_ref().map(|_| retry_key(&ask));
    let starts = ask.conversation_id.is_none();
    let thread = ask
        .conversation_id
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let id = Uuid::new_v4().to_string();
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO turns(thread,id,prompt,answer,request_key,starts_thread,owner,is_status) VALUES (?,?,?,?,?,?,?,?)",
    )
    .bind(&thread)
    .bind(&id)
    .bind(if private { "[Private action]" } else { &ask.text })
    .bind(if private { "Private request. Check the destination before trying again." } else { &answer })
    .bind(ask.request_id.as_deref().filter(|_| owner == "owner"))
    .bind(starts).bind(owner).bind(is_status)
    .execute(&mut *tx)
    .await?;
    if owner != "owner"
        && let Some(key) = &ask.request_id
    {
        sqlx::query("INSERT INTO device_requests(owner,request_key,turn_id) VALUES(?,?,?)")
            .bind(owner)
            .bind(key)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    if private {
        sqlx::query("INSERT INTO private_turns(turn_id,digest) VALUES (?,?)")
            .bind(&id)
            .bind(key.unwrap_or_default())
            .execute(&mut *tx)
            .await?;
    }
    if let Kind::Work(ref refs, ref seen) = kind {
        sqlx::query("INSERT INTO work_focus(turn_id,refs) VALUES(?,?)")
            .bind(&id)
            .bind(refs)
            .execute(&mut *tx)
            .await?;
        for notice in seen {
            sqlx::query("DELETE FROM work_notices WHERE id=?")
                .bind(notice)
                .execute(&mut *tx)
                .await?;
        }
    }
    if let Kind::Resume(source) = kind {
        sqlx::query("INSERT INTO handoffs(turn_id,source) VALUES (?,?)")
            .bind(&id)
            .bind(source)
            .execute(&mut *tx)
            .await?;
    }
    if image {
        // The turn INSERT already holds the write lock. Capacity and
        // retry keys therefore cannot race a second submission.
        let n = sqlx::query(
            "INSERT INTO image_jobs(turn_id,state) SELECT ?, 'queued'
            WHERE (SELECT count(*) FROM image_jobs WHERE state IN ('queued','rendering'))<3",
        )
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        if n.rows_affected() == 0 {
            return Err(Failure::Busy);
        }
    }
    if !sources.is_empty() {
        sqlx::query("INSERT INTO turn_sources(turn_id,payload) VALUES(?,?)")
            .bind(&id)
            .bind(json!(sources).to_string())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Turn {
        verbatim: false,
        editable: false,
        action_id: None,
        action_preview: None,
        image_id: image.then(|| id.clone()),
        sources,
        conversation_id: thread,
        turn_id: id,
        text: answer,
    })
}

pub async fn conversations(db: &SqlitePool, owner: &str, agents: bool) -> Result<Value> {
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT thread, count(*), max(created) FROM turns
         WHERE owner=? AND (is_status=0 OR ?) GROUP BY thread ORDER BY max(seq) DESC LIMIT 50",
    )
    .bind(owner)
    .bind(agents)
    .fetch_all(db)
    .await?;
    Ok(
        json!({"conversations":rows.into_iter().map(|(id,count,time)|
        json!({"conversation_id":id,"turns":count,"updated_at":time})).collect::<Vec<_>>()}),
    )
}

pub async fn history(
    db: &SqlitePool,
    owner: &str,
    agents: bool,
    id: &str,
    limit: i64,
) -> Result<Vec<Value>> {
    type Exchange = (
        String,
        String,
        String,
        i64,
        Option<String>,
        bool,
        bool,
        bool,
    );
    let rows: Vec<Exchange> = sqlx::query_as(
        "SELECT id,prompt,answer,created,payload,is_status,EXISTS(SELECT 1 FROM image_jobs WHERE turn_id=turns.id),EXISTS(SELECT 1 FROM private_turns WHERE turn_id=turns.id) FROM turns LEFT JOIN turn_sources ON turn_id=turns.id WHERE owner=? AND (is_status=0 OR ?) AND thread=? ORDER BY seq DESC LIMIT ?",
    )
    .bind(owner).bind(agents).bind(id)
    .bind(limit)
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Err(Failure::NotFound);
    }
    rows.into_iter()
        .rev()
        .map(
            |(key, user, assistant, ts, sources, is_status, image, private)| {
                let mut turn =
                    json!({"turn_id":key,"user":user,"assistant":assistant,"created_at":ts});
                if private {
                    turn["private"] = json!(true);
                }
                if image {
                    turn["image_id"] = json!(key);
                }
                if is_status {
                    turn["agent_status"] = json!(true);
                }
                if let Some(data) = sources {
                    turn["sources"] = serde_json::from_str(&data).map_err(|_| Failure::Database)?;
                }
                Ok(turn)
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn owner_survives_upgrade() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&db)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO turns(thread,id,prompt,answer,request_key,starts_thread)
                     VALUES ('old','turn','hello','world','one',1)",
        )
        .execute(&db)
        .await
        .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        let ask = Ask {
            revise_id: None,
            text: "hello".to_owned(),
            request_id: Some("one".to_owned()),
            conversation_id: None,
        };
        assert_eq!(
            replay(&db, "owner", true, &ask)
                .await
                .unwrap()
                .unwrap()
                .text,
            "world"
        );
        assert!(replay(&db, "speaker", true, &ask).await.unwrap().is_none());
        assert!(matches!(
            history(&db, "speaker", true, "old", 8).await,
            Err(Failure::NotFound)
        ));
    }
    #[tokio::test]
    async fn order_and_recent_window() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        let mut id = None;
        for i in 0..12 {
            let ask = Ask {
                revise_id: None,
                conversation_id: id,
                text: format!("sample {i}"),
                request_id: Some(i.to_string()),
            };
            let reply = create(
                &db,
                "owner",
                false,
                ask,
                format!("answer {i}"),
                vec![],
                Kind::Chat,
            )
            .await
            .unwrap();
            id = Some(reply.conversation_id);
        }
        let id = id.unwrap();
        let h = history(&db, "owner", true, &id, 8).await.unwrap();
        assert_eq!(h.len(), 8);
        assert_eq!(h[0]["user"], "sample 4");
        assert_eq!(h[7]["assistant"], "answer 11");
        assert_eq!(
            conversations(&db, "owner", true).await.unwrap()["conversations"][0]["turns"],
            12
        );
        let mut ask = Ask {
            revise_id: None,
            conversation_id: None,
            text: "sample 0".into(),
            request_id: Some("0".into()),
        };
        assert_eq!(
            replay(&db, "owner", true, &ask)
                .await
                .unwrap()
                .unwrap()
                .conversation_id,
            id
        );
        ask.conversation_id = Some(id);
        assert!(matches!(
            replay(&db, "owner", true, &ask).await,
            Err(Failure::Conflict)
        ));
    }
}
