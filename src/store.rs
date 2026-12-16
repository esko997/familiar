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
    // One row is a complete exchange. Never hold an SQLite transaction during inference.
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&db)
        .await?;
    Ok(db)
}

pub async fn replay(db: &SqlitePool, ask: &Ask) -> Result<Option<Turn>> {
    let Some(key) = ask.request_id.as_ref() else {
        return Ok(None);
    };
    let row: Option<(String, String, String, String, bool)> = sqlx::query_as(
        "SELECT thread, id, prompt, answer, starts_thread FROM turns WHERE request_key = ?",
    )
    .bind(key)
    .fetch_optional(db)
    .await?;
    if let Some((thread, id, prompt, answer, starts)) = row {
        if prompt != ask.text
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
        return Ok(Some(Turn {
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
    ask: Ask,
    answer: String,
    sources: Vec<Source>,
) -> Result<Turn> {
    let starts = ask.conversation_id.is_none();
    let thread = ask
        .conversation_id
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let id = Uuid::new_v4().to_string();
    let mut tx = db.begin().await?;
    sqlx::query(
        "INSERT INTO turns(thread,id,prompt,answer,request_key,starts_thread) VALUES (?,?,?,?,?,?)",
    )
    .bind(&thread)
    .bind(&id)
    .bind(ask.text)
    .bind(&answer)
    .bind(ask.request_id)
    .bind(starts)
    .execute(&mut *tx)
    .await?;
    if !sources.is_empty() {
        sqlx::query("INSERT INTO turn_sources(turn_id,payload) VALUES(?,?)")
            .bind(&id)
            .bind(json!(sources).to_string())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Turn {
        sources,
        conversation_id: thread,
        turn_id: id,
        text: answer,
    })
}

pub async fn conversations(db: &SqlitePool) -> Result<Value> {
    let rows:Vec<(String,i64,i64)>=sqlx::query_as(
     "SELECT thread, count(*), max(created) FROM turns GROUP BY thread ORDER BY max(seq) DESC LIMIT 50")
      .fetch_all(db).await?;
    Ok(
        json!({"conversations":rows.into_iter().map(|(id,count,time)|
        json!({"conversation_id":id,"turns":count,"updated_at":time})).collect::<Vec<_>>()}),
    )
}

pub async fn history(db: &SqlitePool, id: &str, limit: i64) -> Result<Vec<Value>> {
    let rows: Vec<(String, String, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT id,prompt,answer,created,payload FROM turns LEFT JOIN turn_sources ON turn_id=turns.id WHERE thread=? ORDER BY seq DESC LIMIT ?",
    )
    .bind(id)
    .bind(limit)
    .fetch_all(db)
    .await?;
    if rows.is_empty() {
        return Err(Failure::NotFound);
    }
    rows.into_iter()
        .rev()
        .map(|(key, user, assistant, ts, sources)| {
            let mut turn = json!({"turn_id":key,"user":user,"assistant":assistant,"created_at":ts});
            if let Some(data) = sources {
                turn["sources"] = serde_json::from_str(&data).map_err(|_| Failure::Database)?;
            }
            Ok(turn)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn order_and_recent_window() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&db)
            .await
            .unwrap();
        let mut id = None;
        for i in 0..12 {
            let ask = Ask {
                conversation_id: id,
                text: format!("sample {i}"),
                request_id: Some(i.to_string()),
            };
            let reply = create(&db, ask, format!("answer {i}"), vec![])
                .await
                .unwrap();
            id = Some(reply.conversation_id);
        }
        let id = id.unwrap();
        let h = history(&db, &id, 8).await.unwrap();
        assert_eq!(h.len(), 8);
        assert_eq!(h[0]["user"], "sample 4");
        assert_eq!(h[7]["assistant"], "answer 11");
        assert_eq!(
            conversations(&db).await.unwrap()["conversations"][0]["turns"],
            12
        );
        let mut ask = Ask {
            conversation_id: None,
            text: "sample 0".into(),
            request_id: Some("0".into()),
        };
        assert_eq!(
            replay(&db, &ask).await.unwrap().unwrap().conversation_id,
            id
        );
        ask.conversation_id = Some(id);
        assert!(matches!(replay(&db, &ask).await, Err(Failure::Conflict)));
    }
}
