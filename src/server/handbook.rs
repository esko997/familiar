//! A local, single-purpose MCP peer. The connector supplies data only.
//! No model-controlled executable, paths, environment, tool names or URLs.
use super::*;
use std::path::{Path as FilePath, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::time::{Duration, timeout};

pub(super) struct Handbook {
    server: PathBuf,
    edition: PathBuf,
}

impl Handbook {
    pub(super) fn open(dir: Option<&FilePath>) -> anyhow::Result<Option<Self>> {
        let Some(dir) = dir else { return Ok(None) };
        let edition = dir.join("handbook.json");
        if !edition.try_exists()? {
            return Ok(None);
        }
        let meta = edition.symlink_metadata()?;
        let server = std::env::current_exe()?.with_file_name("lilac-handbook-mcp");
        anyhow::ensure!(
            meta.is_file() && meta.len() <= 8 * 1024 * 1024 && server.is_file(),
            "invalid Handbook edition or missing companion"
        );
        Ok(Some(Self { server, edition }))
    }

    async fn search_raw(&self, query: &str, limit: u32, max_chars: u32) -> Result<Value> {
        let mut child = Command::new(&self.server)
            .arg("--edition")
            .arg(&self.edition)
            .env_clear()
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Failure::Unavailable)?;
        let mut input = child.stdin.take().ok_or(Failure::Unavailable)?;
        let mut output = BufReader::new(child.stdout.take().ok_or(Failure::Unavailable)?);
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-06-18","capabilities":{},
                      "clientInfo":{"name":"familiar","version":env!("CARGO_PKG_VERSION")}}}),
        )
        .await?;
        let init = receive(&mut output, 1).await?;
        if init["protocolVersion"] != "2025-06-18"
            || init["serverInfo"]["name"] != "lilac-handbook"
            || !init["capabilities"]["tools"].is_object()
        {
            return Err(Failure::Unavailable);
        }
        send(
            &mut input,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await?;
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"handbook_search",
                      "arguments":{"query":query,"depth":"user","limit":limit,"max_chars":max_chars}}}),
        )
        .await?;
        drop(input);
        let result = receive(&mut output, 2).await?;
        if !child
            .wait()
            .await
            .map_err(|_| Failure::Unavailable)?
            .success()
        {
            return Err(Failure::Unavailable);
        }
        Ok(result)
    }

    async fn search(&self, query: &str) -> Result<String> {
        let result = self.search_raw(query, 1, 320).await?;
        answer(&result)
    }
}

async fn send(input: &mut ChildStdin, request: Value) -> Result<()> {
    input
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(|_| Failure::Unavailable)
}

async fn receive(output: &mut BufReader<ChildStdout>, id: u64) -> Result<Value> {
    let mut line = Vec::new();
    output
        .take(16 * 1024)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if !line.ends_with(b"\n") {
        return Err(Failure::Unavailable);
    }
    let mut response: Value = serde_json::from_slice(&line).map_err(|_| Failure::Unavailable)?;
    if response["jsonrpc"] != "2.0"
        || response["id"] != id
        || response.get("error").is_some()
        || !response["result"].is_object()
        || response["result"]["isError"] == true
    {
        return Err(Failure::Unavailable);
    }
    Ok(response["result"].take())
}

fn answer(result: &Value) -> Result<String> {
    let data = &result["structuredContent"];
    let hits = data["hits"].as_array().ok_or(Failure::Unavailable)?;
    if data["depth"] != "user" || hits.len() > 1 {
        return Err(Failure::Unavailable);
    }
    let Some(hit) = hits.first() else {
        return Ok("I couldn’t find that in the Generix Handbook.".into());
    };
    let excerpt = hit["excerpt"].as_str().ok_or(Failure::Unavailable)?;
    if excerpt.trim().is_empty() || excerpt.chars().count() > 320 {
        return Err(Failure::Unavailable);
    }
    // Prefer complete sentences from the matching paragraph to a clipped
    // example or the instructions at the start of the next paragraph.
    let paragraph = excerpt.lines().next().unwrap_or_default().trim();
    let end = paragraph
        .rfind(['.', '?', '!'])
        .filter(|&i| paragraph[i + 1..].is_empty() || paragraph[i + 1..].starts_with(' '));
    let spoken = end.map_or(paragraph, |i| &paragraph[..=i]);
    let prose = spoken
        .replace(['`', '*'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if prose.is_empty() {
        return Err(Failure::Unavailable);
    }
    let source = if hit["verification"] == "current" {
        "Generix Handbook"
    } else {
        "Generix Handbook, pending review"
    };
    Ok(format!("{source}. {prose}"))
}

pub(super) fn parse(text: &str) -> Option<String> {
    let text = text
        .trim()
        .trim_end_matches(['.', '?', '!'])
        .to_ascii_lowercase();
    [
        "search the generix handbook for ",
        "search the handbook for ",
        "look up in the handbook ",
        "generix handbook ",
        "handbook ",
        "rtfm ",
    ]
    .iter()
    .find_map(|prefix| text.strip_prefix(prefix))
    .map(|q| q.trim().to_owned())
}

fn normalize_query(q: &str) -> String {
    let spoken = q.to_ascii_lowercase();
    if let Some(rest) = spoken.strip_prefix("lilac ") {
        let rest = rest
            .strip_prefix("control")
            .or_else(|| rest.strip_prefix("c t l"))
            .filter(|tail| tail.is_empty() || tail.starts_with(' '))
            .map(|tail| format!("ctl{tail}"))
            .unwrap_or_else(|| rest.to_owned());
        format!(
            "lilac-{}",
            rest.replace("host d", "hostd").replace("log d", "logd")
        )
    } else {
        spoken
    }
}

/// Composable local Handbook read for the inquiry harness. Returns structured
/// user-layer excerpts so the model can synthesize Handbook docs with SIDE2/memory.
pub(super) async fn query_tool(app: &App, query: &str) -> Result<Value> {
    let book = app.handbook.as_ref().ok_or(Failure::Unavailable)?;
    let q = query.trim();
    if q.is_empty() || q.chars().count() > 160 || q.chars().any(char::is_control) {
        return Err(Failure::BadInput);
    }
    let lookup = normalize_query(q);
    let result = timeout(Duration::from_secs(4), book.search_raw(&lookup, 3, 900))
        .await
        .map_err(|_| Failure::Timeout)??;
    let data = &result["structuredContent"];
    let hits = data["hits"].as_array().ok_or(Failure::Unavailable)?;
    if data["depth"] != "user" {
        return Err(Failure::Unavailable);
    }
    let mut items = Vec::new();
    for hit in hits.iter().take(3) {
        let Some(raw) = hit["excerpt"].as_str() else {
            continue;
        };
        let excerpt = raw
            .replace(['`', '*'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if excerpt.is_empty() {
            continue;
        }
        let mut entry = json!({
            "excerpt": excerpt,
            "verification": hit["verification"].as_str().unwrap_or("pending")
        });
        if let Some(title) = hit["title"].as_str().filter(|s| !s.is_empty()) {
            entry["title"] = json!(title);
        }
        if let Some(page) = hit["id"].as_str().filter(|s| !s.is_empty()) {
            entry["page"] = json!(page);
        }
        items.push(entry);
    }
    Ok(json!({
        "state": if items.is_empty() { "empty" } else { "ok" },
        "source": "Generix Handbook (local)",
        "hits": items
    }))
}

pub(super) async fn handle(
    app: &App,
    client: &Identity,
    input: Ask,
    query: String,
) -> Result<Turn> {
    if !client.can(Scope::Search) {
        return Err(Failure::Forbidden);
    }
    let book = app.handbook.as_ref().ok_or(Failure::Unavailable)?;
    let q = query.trim();
    if q.is_empty() || q.chars().count() > 160 || q.chars().any(char::is_control) {
        return Err(Failure::BadInput);
    }
    // A speech recognizer frequently separates the prefix or spells out ctl.
    let lookup = normalize_query(q);
    let reply = timeout(Duration::from_secs(3), book.search(&lookup))
        .await
        .map_err(|_| Failure::Timeout)??;
    let mut turn = store::create(
        &app.db,
        &client.id,
        false,
        input,
        reply,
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
    fn explicit_requests_only() {
        assert_eq!(
            parse("Search the Generix Handbook for lilac-ctl pkg?").as_deref(),
            Some("lilac-ctl pkg")
        );
        assert_eq!(parse("Ask Claude about the handbook"), None);
        assert_eq!(parse("Remember a handbook suggestion"), None);
    }

    #[test]
    fn speak_only_a_bounded_user_hit() {
        let mut response = json!({"structuredContent":{"depth":"user",
            "hits":[{"excerpt":"Run `demo`.", "verification":"current"}]}});
        assert_eq!(answer(&response).unwrap(), "Generix Handbook. Run demo.");
        response["structuredContent"]["hits"][0]["excerpt"] = json!("A sentence. Incomp");
        assert_eq!(answer(&response).unwrap(), "Generix Handbook. A sentence.");
        response["structuredContent"]["hits"][0]["excerpt"] = json!("λ".repeat(321));
        assert!(answer(&response).is_err());
        response["structuredContent"]["hits"] = json!([]);
        assert!(answer(&response).unwrap().contains("couldn’t find"));
        response["structuredContent"]["depth"] = json!("designer");
        assert!(answer(&response).is_err());
    }
}
