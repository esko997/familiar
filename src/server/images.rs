//! Explicit drawing requests only. No calls from a planner or model tool stream.
use super::{Failure, Identity, Result, Scope, Shared};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::{io::Cursor, sync::Arc, time::Duration};
use tokio::{sync::Notify, task::JoinHandle};

const SIZE: u32 = 512;
const KEEP: i64 = 24;
const MAX_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn validate(prompt: &str) -> Result<()> {
    if prompt.trim().is_empty()
        || prompt.len() > 1024
        || prompt.contains(['<', '>'])
        || prompt.chars().any(char::is_control)
    {
        return Err(Failure::BadInput);
    }
    Ok(())
}

// Strip only a leading request. Retain the original casing and punctuation
// in the subject. "How do I draw ...?" and negative instructions stay chat.
pub(super) fn description(text: &str) -> Option<&str> {
    fn strip<'a>(s: &'a str, phrases: &[&str]) -> Option<&'a str> {
        for prefix in phrases {
            if s.get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
            {
                let rest = &s[prefix.len()..];
                if rest.starts_with([' ', ',', '\t']) {
                    return Some(rest.trim_start_matches([' ', ',', '\t']));
                }
            }
        }
        None
    }
    let mut phrase = text.trim();
    for group in [
        &["hey familiar", "familiar"][..],
        &["please"],
        &["can you", "could you", "would you"],
        &["please"],
    ] {
        phrase = strip(phrase, group).unwrap_or(phrase);
    }
    let command = strip(phrase, &["draw", "paint", "illustrate"]);
    let mut subject = command.or_else(|| strip(phrase, &["create", "make", "generate"]))?;
    subject = strip(subject, &["me"]).unwrap_or(subject);
    let noun = strip(
        subject,
        &[
            "a picture of",
            "an image of",
            "a drawing of",
            "a photo of",
            "an illustration of",
            "a painting of",
            "a portrait of",
            "a sketch of",
        ],
    );
    let prompt = noun.or(command.map(|_| subject))?.trim();
    let lower = prompt.to_lowercase();
    if !prompt.chars().any(char::is_alphanumeric)
        || lower.starts_with(['\'', '"'])
        || [
            "don't",
            "don’t",
            "do not",
            "never mind",
            "cancel",
            "no image",
            "no picture",
            "not ",
        ]
        .iter()
        .any(|v| lower.starts_with(v))
        || (noun.is_none()
            && [
                "a conclusion",
                "conclusions",
                "a comparison",
                "a distinction",
                "the line",
                "on ",
                "from ",
                "attention ",
                "a blank",
                "lots ",
                "a card from",
                "up ",
                "breath",
                "a parallel",
                "parallels",
                "near ",
                "the curtains",
                "cards ",
            ]
            .iter()
            .any(|v| lower.starts_with(v)))
    {
        return None;
    }
    Some(prompt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Drawing {
    prompt: String,
    request_id: Option<String>,
}
pub(super) async fn create(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Json(d): Json<Drawing>,
) -> Result<(StatusCode, Json<crate::Turn>)> {
    validate(&d.prompt)?;
    let ask = crate::Ask {
        revise_id: None,
        text: format!("Draw a picture of {}", d.prompt.trim()),
        request_id: d.request_id,
        conversation_id: None,
    };
    if description(&ask.text).is_none() {
        return Err(Failure::BadInput);
    }
    let turn = super::handle_turn(&app, &client, ask, None, None, true).await?;
    Ok((StatusCode::ACCEPTED, Json(turn)))
}

pub(super) struct Renderer {
    signal: Arc<Notify>,
    task: JoinHandle<()>,
}
impl Drop for Renderer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Renderer {
    pub fn wake(&self) {
        self.signal.notify_one();
    }
    pub async fn open(db: &SqlitePool, endpoint: Option<&str>) -> anyhow::Result<Option<Self>> {
        // Never resubmit a job after losing track of an external render.
        sqlx::query("UPDATE image_jobs SET state='failed',finished=unixepoch() WHERE state IN ('rendering','queued')").execute(db).await?;
        let Some(endpoint) = endpoint else {
            return Ok(None);
        };
        let url = reqwest::Url::parse(endpoint)?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path().ends_with("/sdapi/v1/txt2img"),
            "expected an HTTP(S) /sdapi/v1/txt2img image endpoint"
        );
        let client = crate::http(150, None)?;
        let db = db.clone();
        let signal = Arc::new(Notify::new());
        let notify = signal.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _=notify.notified()=>{},
                    _=tokio::time::sleep(Duration::from_secs(30))=>{},
                }
                loop {
                    match process(&db, &client, &url).await {
                        Ok(true) => continue,
                        Ok(false) => break,
                        Err(_) => {
                            eprintln!("Image queue storage unavailable");
                            break;
                        }
                    }
                }
            }
        });
        Ok(Some(Self { signal, task }))
    }
}

async fn process(db: &SqlitePool, client: &reqwest::Client, url: &reqwest::Url) -> Result<bool> {
    // A failed final SQLite write can strand the previous job. This is
    // the sole worker, so nothing should still be rendering at this point.
    sqlx::query(
        "UPDATE image_jobs SET state='failed', finished=unixepoch() WHERE state='rendering'",
    )
    .execute(db)
    .await?;
    let next: Option<(String, String, String)> = sqlx::query_as(
        "SELECT id,owner,prompt FROM image_jobs JOIN turns ON id=turn_id
         WHERE state='queued' ORDER BY seq LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    let Some((id, owner, text)) = next else {
        return Ok(false);
    };
    sqlx::query("UPDATE image_jobs SET state='rendering' WHERE turn_id=?")
        .bind(&id)
        .execute(db)
        .await?;
    let png = match description(&text) {
        Some(prompt) => render(client, url, prompt).await.ok(),
        None => None,
    };
    let state = if png.is_some() { "ready" } else { "failed" };
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE image_jobs SET state=?,finished=unixepoch(),png=? WHERE turn_id=?")
        .bind(state)
        .bind(png)
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE image_jobs SET png=NULL,state='expired' WHERE turn_id IN
        (SELECT id FROM turns JOIN image_jobs ON turn_id=id WHERE owner=? AND state='ready'
        ORDER BY seq DESC LIMIT -1 OFFSET ?)",
    )
    .bind(owner)
    .bind(KEEP)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

async fn render(client: &reqwest::Client, url: &reqwest::Url, prompt: &str) -> Result<Vec<u8>> {
    let response = client
        .post(url.clone())
        .json(&json!({
            "prompt":prompt,"width":SIZE,"height":SIZE,"batch_size":1,"n_iter":1,
            "steps":8,"sampler_name":"euler","scheduler":"discrete","cfg_scale":1.0,
            "seed":-1,"save_images":false,"send_images":true
        }))
        .send()
        .await;
    let bytes = crate::upstream::bounded(response, MAX_BYTES).await?;
    tokio::task::spawn_blocking(move || {
        #[derive(Deserialize)]
        struct Output {
            images: [String; 1],
        }
        let out: Output = serde_json::from_slice(&bytes).map_err(|_| Failure::Upstream)?;
        let raw = STANDARD
            .decode(&out.images[0])
            .map_err(|_| Failure::Upstream)?;
        let rgb = pixels(&raw)?;
        let mut clean = vec![];
        {
            let mut encoder = png::Encoder::new(&mut clean, SIZE, SIZE);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(|_| Failure::Upstream)?;
            writer
                .write_image_data(&rgb)
                .map_err(|_| Failure::Upstream)?;
            writer.finish().map_err(|_| Failure::Upstream)?;
        }
        Ok(clean)
    })
    .await
    .map_err(|_| Failure::Upstream)?
}

// Validate the actual dimensions before allocation. Drop ancillary chunks,
// including provider metadata, before storing or serving any image.
fn pixels(raw: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = png::Decoder::new(Cursor::new(raw));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| Failure::Upstream)?;
    if reader.info().size() != (SIZE, SIZE) || reader.info().animation_control.is_some() {
        return Err(Failure::Upstream);
    }
    let mut raw = vec![0; reader.output_buffer_size().ok_or(Failure::Upstream)?];
    let info = reader.next_frame(&mut raw).map_err(|_| Failure::Upstream)?;
    match info.color_type {
        png::ColorType::Rgb => Ok(raw),
        png::ColorType::Rgba => Ok(raw
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect()),
        _ => Err(Failure::Upstream),
    }
}

fn grants(client: &Identity) -> String {
    if client.can(Scope::Dashboard) {
        json!(client.images_for).to_string()
    } else {
        json!([client.id]).to_string()
    }
}
async fn jobs(app: &Shared, client: &Identity, id: Option<String>) -> Result<Vec<Value>> {
    let rows=sqlx::query(
        "SELECT id, owner, created, finished,state FROM turns JOIN image_jobs ON id=turn_id
        WHERE owner IN (SELECT value FROM json_each(?)) AND (?2 IS NULL OR id=?2) AND state!='expired'
        ORDER BY seq DESC LIMIT 50"
    ).bind(grants(client)).bind(id).fetch_all(&app.db).await?;
    Ok(rows.into_iter().map(|r|json!({
        "image_id":r.get::<String,_>("id"),"owner":r.get::<String,_>("owner"),
        "created_at":r.get::<i64,_>("created"),"finished_at":r.get::<Option<i64>,_>("finished"),
        "state":r.get::<String,_>("state")
    })).collect())
}
pub(super) async fn list(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
) -> Result<Json<Value>> {
    Ok(Json(json!({"images":jobs(&app,&client,None).await?})))
}
pub(super) async fn status(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    jobs(&app, &client, Some(id))
        .await?
        .pop()
        .map(Json)
        .ok_or(Failure::NoImage)
}
async fn content(app: &Shared, client: &Identity, id: String, small: bool) -> Result<Response> {
    let row: Option<(String, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT state,png FROM turns JOIN image_jobs ON id=turn_id
         WHERE owner IN (SELECT value FROM json_each(?)) AND (?2 IS NULL OR id=?2) AND state!='expired'
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(grants(client))
    .bind(if small && id == "latest" && client.can(Scope::Images) { None } else { Some(id) })
    .fetch_optional(&app.db)
    .await?;
    let (state, bytes) = row.ok_or(Failure::NoImage)?;
    let Some(bytes) = bytes else {
        if state == "failed" {
            return Err(Failure::Upstream);
        }
        return Ok(StatusCode::ACCEPTED.into_response());
    };
    let (mime, data) = if small {
        let raw = tokio::task::spawn_blocking(move || {
            let rgb = pixels(&bytes)?;
            let mut out = Vec::with_capacity(240 * 240 * 2);
            for y in 0..240 {
                for x in 0..240 {
                    let at = (y * 512 / 240 * 512 + x * 512 / 240) * 3;
                    let p = &rgb[at..];
                    let c =
                        ((p[0] as u16 >> 3) << 11) | ((p[1] as u16 >> 2) << 5) | (p[2] as u16 >> 3);
                    // CoreS3 M5Canvas expects high byte first for this RGB565 blit.
                    out.extend(c.to_be_bytes());
                }
            }
            Ok::<_, Failure>(out)
        })
        .await
        .map_err(|_| Failure::Upstream)??;
        ("application/octet-stream", raw)
    } else {
        ("image/png", bytes)
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        data,
    )
        .into_response())
}
pub(super) async fn png_file(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Response> {
    content(&app, &client, id, false).await
}
pub(super) async fn preview(
    State(app): State<Shared>,
    Extension(client): Extension<Identity>,
    Path(id): Path<String>,
) -> Result<Response> {
    content(&app, &client, id, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_requests_only() {
        for s in [
            "Please draw me a picture of Nova.",
            "Hey Familiar, can you please generate an image of Nova.",
            "Paint Nova.",
            "Create a painting of Nova.",
        ] {
            assert_eq!(description(s), Some("Nova."));
        }
        assert_eq!(description("Draw a cardinal"), Some("a cardinal"));
        for s in [
            "Draw ...",
            "How can I draw a bear?",
            "Don't draw a bear.",
            "Tell me how to paint trees",
            "“Draw me a bear”",
            "Paint",
            "Make me a cake",
            "Draw a conclusion about cats",
            "Draw from experience",
            "Can you draw attention to this?",
            "Generate an image description",
            "こんにちは",
        ] {
            assert_eq!(description(s), None, "{s}");
        }
        for s in ["", "line\nbreak", "<lora:test>", &"x".repeat(1025)] {
            assert!(validate(s).is_err());
        }
    }
}
