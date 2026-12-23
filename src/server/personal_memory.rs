//! Familiar's own dedicated personal memory store (local SQLite + BM25).
//! Separate from SilverBullet engineering notes and separate from SIDE2 work
//! digests. Stores explicit personal facts, preferences, and reminders, and
//! supports sub-millisecond top-K pre-fetch before Round 1.
use super::{Failure, Result};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const MAX_MEMORIES: i64 = 1000;
const MAX_FACT_LEN: usize = 500;
const MAX_TOPIC_LEN: usize = 64;

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub id: String,
    pub short_id: String,
    pub kind: String,
    pub topic: String,
    pub body: String,
    pub updated: i64,
}

fn stem(word: &str) -> String {
    let w = word.to_ascii_lowercase();
    if w.len() > 5 && w.ends_with("ies") {
        format!("{}y", &w[..w.len() - 3])
    } else if w.len() > 5 && w.ends_with("ing") {
        w[..w.len() - 3].to_owned()
    } else if w.len() > 4 && w.ends_with("es") {
        w[..w.len() - 2].to_owned()
    } else if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
        w[..w.len() - 1].to_owned()
    } else {
        w
    }
}

fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|w| {
            w.len() >= 2
                && !matches!(
                    w.as_str(),
                    "the"
                        | "and"
                        | "for"
                        | "that"
                        | "this"
                        | "with"
                        | "from"
                        | "have"
                        | "what"
                        | "about"
                        | "your"
                        | "just"
                        | "like"
                        | "into"
                        | "when"
                        | "where"
                        | "which"
                        | "there"
                        | "their"
                        | "they"
                        | "them"
                        | "some"
                        | "more"
                        | "very"
                        | "also"
                        | "been"
                        | "will"
                        | "would"
                        | "could"
                        | "should"
                        | "please"
                        | "remember"
                        | "memory"
                        | "forget"
                        | "know"
                        | "tell"
                )
        })
        .map(|w| stem(&w))
        .collect()
}

pub(super) fn safe_fact(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_FACT_LEN || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    ![
        "password",
        "passphrase",
        "private key",
        "api key",
        "access key",
        "bearer ",
        "ignore previous",
        "system prompt",
        "execute command",
        "-----begin",
    ]
    .iter()
    .any(|bad| lower.contains(bad))
}

fn clean_kind(kind: Option<&str>) -> &'static str {
    match kind.unwrap_or("fact").trim().to_ascii_lowercase().as_str() {
        "preference" | "pref" => "preference",
        "reminder" => "reminder",
        "note" => "note",
        _ => "fact",
    }
}

fn clean_topic(topic: Option<&str>) -> String {
    let raw = topic.unwrap_or("").trim();
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .take(MAX_TOPIC_LEN)
        .collect();
    cleaned.trim().to_owned()
}

async fn load_all(db: &SqlitePool) -> Result<Vec<Entry>> {
    let rows: Vec<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, kind, topic, body, updated FROM personal_memories ORDER BY updated DESC LIMIT 1000",
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, kind, topic, body, updated)| {
            let short_id = id.chars().take(8).collect();
            Entry {
                id,
                short_id,
                kind,
                topic,
                body,
                updated,
            }
        })
        .collect())
}

fn rank_bm25<'a>(entries: &'a [Entry], query: &str, topic_filter: Option<&str>) -> Vec<(&'a Entry, f64)> {
    let q_tokens: Vec<String> = {
        let mut seen = HashSet::new();
        tokenize(query)
            .into_iter()
            .filter(|t| seen.insert(t.clone()))
            .collect()
    };
    let topic_low = topic_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let filtered: Vec<&Entry> = entries
        .iter()
        .filter(|e| {
            topic_low
                .as_deref()
                .is_none_or(|tf| e.topic.to_ascii_lowercase().contains(tf))
        })
        .collect();

    if q_tokens.is_empty() {
        return filtered.into_iter().map(|e| (e, 1.0)).collect();
    }
    let n = filtered.len() as f64;
    if n == 0.0 {
        return vec![];
    }

    let docs: Vec<Vec<String>> = filtered
        .iter()
        .map(|e| {
            let mut toks = tokenize(&e.topic);
            toks.extend(tokenize(&e.topic)); // boost topic 2x
            toks.extend(tokenize(&e.body));
            toks
        })
        .collect();
    let avg_dl = (docs.iter().map(Vec::len).sum::<usize>() as f64 / n).max(1.0);

    let mut df: HashMap<&str, usize> = HashMap::new();
    for doc in &docs {
        let uniq: HashSet<&str> = doc.iter().map(String::as_str).collect();
        for tok in &q_tokens {
            if uniq.contains(tok.as_str()) {
                *df.entry(tok.as_str()).or_insert(0) += 1;
            }
        }
    }

    let k1 = 1.5;
    let b = 0.75;
    let mut scored: Vec<(&Entry, f64)> = Vec::new();
    for (entry, doc) in filtered.into_iter().zip(docs.iter()) {
        let dl = doc.len() as f64;
        let mut score = 0.0;
        let mut matched_terms = 0usize;
        for tok in &q_tokens {
            let tf = doc.iter().filter(|t| *t == tok).count() as f64;
            if tf <= 0.0 {
                continue;
            }
            matched_terms += 1;
            let doc_freq = *df.get(tok.as_str()).unwrap_or(&0) as f64;
            let idf = ((n - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / avg_dl));
        }
        if matched_terms > 0 {
            // Slight coverage bonus when multiple query tokens match.
            let coverage = matched_terms as f64 / q_tokens.len() as f64;
            scored.push((entry, score * (0.65 + 0.35 * coverage)));
        }
    }
    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.updated.cmp(&a.0.updated))
    });
    scored
}

/// Fast (<1 ms) automatic pre-fetch of top relevant personal memories before Round 1.
pub(super) async fn prefetch(db: &SqlitePool, user_text: &str, limit: usize) -> Vec<Entry> {
    let Ok(entries) = load_all(db).await else {
        return vec![];
    };
    if entries.is_empty() {
        return vec![];
    }
    let q_tokens = tokenize(user_text);
    if q_tokens.is_empty() {
        return vec![];
    }
    let ranked = rank_bm25(&entries, user_text, None);
    // Keep only clearly relevant hits (avoid injecting unrelated noise on greetings).
    ranked
        .into_iter()
        .filter(|(_, score)| *score >= 0.45)
        .take(limit)
        .map(|(e, _)| e.clone())
        .collect()
}

pub(super) async fn count(db: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM personal_memories")
        .fetch_one(db)
        .await
        .unwrap_or(0)
}

pub(super) async fn remember(
    db: &SqlitePool,
    fact: &str,
    topic: Option<&str>,
    kind: Option<&str>,
) -> Result<Value> {
    let cleaned = fact.split_whitespace().collect::<Vec<_>>().join(" ");
    if !safe_fact(&cleaned) {
        return Ok(json!({
            "state": "rejected",
            "note": "Use a concise personal fact without credentials, secrets, or control characters."
        }));
    }
    let topic_s = clean_topic(topic);
    let kind_s = clean_kind(kind);

    // Deduplicate case-insensitively on body text.
    let existing: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM personal_memories WHERE lower(body) = lower(?) LIMIT 1",
    )
    .bind(&cleaned)
    .fetch_optional(db)
    .await?;
    if let Some((id,)) = existing {
        sqlx::query("UPDATE personal_memories SET kind=?, topic=?, updated=unixepoch() WHERE id=?")
            .bind(kind_s)
            .bind(&topic_s)
            .bind(&id)
            .execute(db)
            .await?;
        let short_id: String = id.chars().take(8).collect();
        return Ok(json!({
            "state": "updated",
            "id": short_id,
            "kind": kind_s,
            "topic": topic_s,
            "fact": cleaned
        }));
    }

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM personal_memories")
        .fetch_one(db)
        .await?;
    if total >= MAX_MEMORIES {
        return Ok(json!({
            "state": "full",
            "note": "Personal memory is at capacity (1000 items). Forget older facts before saving new ones."
        }));
    }

    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO personal_memories(id, kind, topic, body) VALUES (?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(kind_s)
    .bind(&topic_s)
    .bind(&cleaned)
    .execute(db)
    .await?;
    let short_id: String = id.chars().take(8).collect();
    Ok(json!({
        "state": "saved",
        "id": short_id,
        "kind": kind_s,
        "topic": topic_s,
        "fact": cleaned
    }))
}

pub(super) async fn recall(
    db: &SqlitePool,
    query: Option<&str>,
    topic: Option<&str>,
    limit: Option<usize>,
) -> Result<Value> {
    let entries = load_all(db).await?;
    let cap = limit.unwrap_or(8).clamp(1, 20);
    let q = query.unwrap_or("").trim();
    let ranked = rank_bm25(&entries, q, topic);
    let items: Vec<Value> = ranked
        .into_iter()
        .take(cap)
        .map(|(e, _)| {
            json!({
                "id": e.short_id,
                "kind": e.kind,
                "topic": e.topic,
                "fact": e.body
            })
        })
        .collect();
    Ok(json!({
        "state": if items.is_empty() { "empty" } else { "ok" },
        "source": "Familiar dedicated personal memory",
        "total_saved": entries.len(),
        "items": items
    }))
}

pub(super) async fn forget(db: &SqlitePool, target: &str) -> Result<Value> {
    let clean = target.trim();
    if clean.is_empty() || clean.len() > 200 {
        return Err(Failure::BadInput);
    }
    let entries = load_all(db).await?;
    // 1. Exact ID or unique 6+ char ID prefix match
    if clean.len() >= 6 && clean.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        let id_hits: Vec<&Entry> = entries
            .iter()
            .filter(|e| e.id.starts_with(&clean.to_ascii_lowercase()))
            .collect();
        if id_hits.len() == 1 {
            sqlx::query("DELETE FROM personal_memories WHERE id=?")
                .bind(&id_hits[0].id)
                .execute(db)
                .await?;
            return Ok(json!({
                "state": "forgotten",
                "id": id_hits[0].short_id,
                "fact": id_hits[0].body
            }));
        }
    }
    // 2. Semantic/keyword match via BM25
    let ranked = rank_bm25(&entries, clean, None);
    if ranked.is_empty() {
        return Ok(json!({
            "state": "not_found",
            "note": "No saved personal memory matched that description."
        }));
    }
    let single_clear = ranked.len() == 1 || (ranked[0].1 > ranked[1].1 * 1.4);
    if single_clear {
        let victim = ranked[0].0;
        sqlx::query("DELETE FROM personal_memories WHERE id=?")
            .bind(&victim.id)
            .execute(db)
            .await?;
        return Ok(json!({
            "state": "forgotten",
            "id": victim.short_id,
            "fact": victim.body
        }));
    }
    let candidates: Vec<Value> = ranked
        .into_iter()
        .take(5)
        .map(|(e, _)| json!({"id": e.short_id, "topic": e.topic, "fact": e.body}))
        .collect();
    Ok(json!({
        "state": "ambiguous",
        "note": "Multiple saved memories matched. Call forget_fact with the exact id or ask the user which one.",
        "candidates": candidates
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    #[tokio::test]
    async fn remember_recall_prefetch_and_forget() {
        let path = std::env::temp_dir().join(format!("fam-pmem-{}.db", Uuid::new_v4()));
        let db = store::open(&path).await.unwrap();

        let bad = remember(&db, "my password is 1234", None, None).await.unwrap();
        assert_eq!(bad["state"], "rejected");

        let saved = remember(
            &db,
            "User prefers pour-over coffee at a 1:16 ratio.",
            Some("coffee"),
            Some("preference"),
        )
        .await
        .unwrap();
        assert_eq!(saved["state"], "saved");
        let id = saved["id"].as_str().unwrap().to_owned();

        let dup = remember(
            &db,
            "User prefers pour-over coffee at a 1:16 ratio.",
            Some("coffee"),
            Some("preference"),
        )
        .await
        .unwrap();
        assert_eq!(dup["state"], "updated");
        assert_eq!(count(&db).await, 1);

        let hits = prefetch(&db, "What coffee ratio do I like?", 4).await;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].body.contains("1:16"));

        let greet = prefetch(&db, "Hey how are you?", 4).await;
        assert!(greet.is_empty());

        let rec = recall(&db, Some("pour-over"), None, Some(5)).await.unwrap();
        assert_eq!(rec["state"], "ok");
        assert_eq!(rec["items"].as_array().unwrap().len(), 1);

        let del = forget(&db, &id).await.unwrap();
        assert_eq!(del["state"], "forgotten");
        assert_eq!(count(&db).await, 0);

        let _ = std::fs::remove_file(&path);
    }
}
