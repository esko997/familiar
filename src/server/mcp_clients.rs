//! Read-only Streamable HTTP MCP client pool for Familiar.
//! Servers, auth tokens, and allowlisted tool names are statically configured
//! in `connectors/mcp.json` on the server host. Model output never controls
//! URLs, credentials, or which tools are exposed.
use super::{Failure, Identity, Result, Scope};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;

const MAX_RESPONSE_BYTES: usize = 20 * 1024;
const DISCOVERY_RETRY_INTERVAL: Duration = Duration::from_secs(30);
const RPC_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    servers: Vec<RawServer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    id: String,
    label: String,
    url: String,
    token_file: Option<String>,
    ca_cert: Option<String>,
    #[serde(default = "default_scope")]
    scope: String,
    #[serde(default)]
    cue: Option<String>,
    tools: Vec<String>,
}

fn default_scope() -> String {
    "search".into()
}

#[derive(Clone)]
pub(super) struct OfferedTool {
    pub exposed_name: String,
    pub server_id: String,
    pub tool_name: String,
    pub schema: Value,
}

struct ServerEntry {
    id: String,
    label: String,
    url: String,
    token: Option<String>,
    scope: Scope,
    cue: &'static str,
    allowlist: Vec<String>,
    allowset: HashSet<String>,
    client: reqwest::Client,
    cache: RwLock<DiscoveryCache>,
}

#[derive(Default)]
struct DiscoveryCache {
    tools: Vec<OfferedTool>,
    discovered: bool,
    last_attempt: Option<Instant>,
}

pub(super) struct McpClients {
    servers: Vec<Arc<ServerEntry>>,
    by_id: HashMap<String, Arc<ServerEntry>>,
}

fn valid_ident(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn valid_tool_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn safe_rel_file(dir: &Path, name: &str) -> anyhow::Result<std::path::PathBuf> {
    anyhow::ensure!(
        !name.is_empty()
            && name.len() <= 128
            && !name.contains('/')
            && !name.contains('\\')
            && !name.contains("..")
            && !name.starts_with('.'),
        "invalid relative connector filename"
    );
    let path = dir.join(name);
    let meta = fs::symlink_metadata(&path)?;
    anyhow::ensure!(meta.is_file() && meta.len() <= 64 * 1024, "invalid connector file");
    Ok(path)
}

fn parse_scope(s: &str) -> anyhow::Result<Scope> {
    match s {
        "search" => Ok(Scope::Search),
        "memory" => Ok(Scope::Memory),
        "agents" => Ok(Scope::Agents),
        _ => anyhow::bail!("unsupported MCP scope: {s}"),
    }
}

fn parse_cue(s: Option<&str>) -> &'static str {
    match s.unwrap_or("") {
        "notes" => "notes",
        "calendar" => "calendar",
        "models" => "default",
        "agents" => "agents",
        "memory" => "memory",
        _ => "default",
    }
}

fn exposed_name(server_id: &str, tool_name: &str) -> String {
    format!("mcp_{}_{}", server_id.replace('-', "_"), tool_name.replace('-', "_"))
}

impl McpClients {
    pub(super) fn open(dir: Option<&Path>) -> anyhow::Result<Option<Self>> {
        let Some(dir) = dir else { return Ok(None) };
        let path = dir.join("mcp.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        anyhow::ensure!(
            fs::metadata(&path)?.len() <= 64 * 1024,
            "oversized mcp.json configuration"
        );
        let raw: RawConfig = serde_json::from_slice(&fs::read(&path)?)
            .map_err(|e| anyhow::anyhow!("invalid mcp.json: {e}"))?;
        anyhow::ensure!(raw.servers.len() <= 8, "too many MCP servers configured");

        let mut servers = Vec::new();
        let mut by_id = HashMap::new();
        for item in raw.servers {
            anyhow::ensure!(valid_ident(&item.id, 24), "invalid MCP server id");
            anyhow::ensure!(!by_id.contains_key(&item.id), "duplicate MCP server id");
            let label = item.label.trim().to_owned();
            anyhow::ensure!(!label.is_empty() && label.len() <= 64, "invalid MCP server label");
            anyhow::ensure!(
                item.url.starts_with("http://") || item.url.starts_with("https://"),
                "MCP url must be http or https"
            );
            anyhow::ensure!(
                !item.tools.is_empty() && item.tools.len() <= 16,
                "MCP server must allowlist 1..=16 tools"
            );
            for t in &item.tools {
                anyhow::ensure!(valid_tool_name(t), "invalid MCP tool name");
            }
            let scope = parse_scope(&item.scope)?;
            let token = match item.token_file.as_deref() {
                Some(file) => {
                    let p = safe_rel_file(dir, file)?;
                    let t = fs::read_to_string(p)?.trim().to_owned();
                    anyhow::ensure!(!t.is_empty(), "empty MCP token file");
                    Some(t)
                }
                None => None,
            };
            let ca_path = match item.ca_cert.as_deref() {
                Some(file) => Some(safe_rel_file(dir, file)?),
                None => None,
            };
            let client = crate::http(RPC_TIMEOUT.as_secs(), ca_path.as_deref())?;
            let allowset: HashSet<String> = item.tools.iter().cloned().collect();
            let entry = Arc::new(ServerEntry {
                id: item.id.clone(),
                label,
                url: item.url,
                token,
                scope,
                cue: parse_cue(item.cue.as_deref()),
                allowlist: item.tools,
                allowset,
                client,
                cache: RwLock::new(DiscoveryCache::default()),
            });
            by_id.insert(item.id, entry.clone());
            servers.push(entry);
        }
        Ok(Some(Self { servers, by_id }))
    }

    pub(super) async fn warm(&self) {
        for srv in &self.servers {
            let _ = srv.ensure_discovered().await;
        }
    }

    pub(super) fn server_ids(&self, client: &Identity) -> Vec<String> {
        self.servers
            .iter()
            .filter(|s| client.can(s.scope))
            .map(|s| s.id.clone())
            .collect()
    }

    pub(super) async fn offered_tools(&self, client: &Identity) -> Vec<OfferedTool> {
        let mut out = Vec::new();
        for srv in &self.servers {
            if !client.can(srv.scope) {
                continue;
            }
            out.extend(srv.ensure_discovered().await);
        }
        out
    }

    pub(super) fn cue_for(&self, server_id: &str) -> &'static str {
        self.by_id
            .get(server_id)
            .map(|s| s.cue)
            .unwrap_or("default")
    }

    pub(super) async fn call(
        &self,
        client: &Identity,
        server_id: &str,
        tool_name: &str,
        arguments: Value,
    ) -> Result<(Value, String)> {
        let srv = self.by_id.get(server_id).ok_or(Failure::Unavailable)?;
        if !client.can(srv.scope) {
            return Err(Failure::Forbidden);
        }
        if !srv.allowset.contains(tool_name) || !arguments.is_object() {
            return Err(Failure::BadInput);
        }
        let result = srv
            .rpc(
                "tools/call",
                json!({"name": tool_name, "arguments": arguments}),
            )
            .await?;
        if result["isError"] == true {
            let msg = result["content"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|c| c["text"].as_str())
                .unwrap_or("tool error");
            return Ok((
                json!({"state": "error", "source": srv.label, "error": truncate_str(msg, 500)}),
                srv.label.clone(),
            ));
        }
        let structured = if result.get("structuredContent").is_some_and(|v| !v.is_null()) {
            result["structuredContent"].clone()
        } else if let Some(text) = result["content"]
            .as_array()
            .and_then(|a| a.first())
            .and_then(|c| c["text"].as_str())
        {
            serde_json::from_str::<Value>(text)
                .unwrap_or_else(|_| json!({"text": truncate_str(text, 8000)}))
        } else {
            json!({"state": "empty"})
        };
        let bounded = bound_value(structured, MAX_RESPONSE_BYTES);
        Ok((
            json!({
                "state": "ok",
                "source": srv.label,
                "result": bounded
            }),
            srv.label.clone(),
        ))
    }
}

impl ServerEntry {
    async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        });
        let mut req = self
            .client
            .post(&self.url)
            .header("Accept", "application/json")
            .json(&body);
        if let Some(tok) = &self.token {
            req = req.bearer_auth(tok);
        }
        let resp = tokio::time::timeout(RPC_TIMEOUT, req.send())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Unavailable)?;
        if !resp.status().is_success() {
            return Err(Failure::Unavailable);
        }
        let bytes = tokio::time::timeout(RPC_TIMEOUT, resp.bytes())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Unavailable)?;
        if bytes.len() > 256 * 1024 {
            return Err(Failure::Unavailable);
        }
        let mut parsed: Value =
            serde_json::from_slice(&bytes).map_err(|_| Failure::Unavailable)?;
        if parsed["jsonrpc"] != "2.0" || parsed.get("error").is_some() {
            return Err(Failure::Unavailable);
        }
        if !parsed["result"].is_object() {
            return Err(Failure::Unavailable);
        }
        Ok(parsed["result"].take())
    }

    async fn ensure_discovered(&self) -> Vec<OfferedTool> {
        {
            let guard = self.cache.read().await;
            if guard.discovered {
                return guard.tools.clone();
            }
            if guard
                .last_attempt
                .is_some_and(|t| t.elapsed() < DISCOVERY_RETRY_INTERVAL)
            {
                return guard.tools.clone();
            }
        }
        let mut guard = self.cache.write().await;
        if guard.discovered {
            return guard.tools.clone();
        }
        if guard
            .last_attempt
            .is_some_and(|t| t.elapsed() < DISCOVERY_RETRY_INTERVAL)
        {
            return guard.tools.clone();
        }
        guard.last_attempt = Some(Instant::now());
        let Ok(result) = self.rpc("tools/list", json!({})).await else {
            return guard.tools.clone();
        };
        let Some(remote_tools) = result["tools"].as_array() else {
            return guard.tools.clone();
        };
        let mut offered = Vec::new();
        for allowed_name in &self.allowlist {
            let Some(def) = remote_tools
                .iter()
                .find(|t| t["name"].as_str() == Some(allowed_name.as_str()))
            else {
                continue;
            };
            let exp = exposed_name(&self.id, allowed_name);
            let desc = def["description"]
                .as_str()
                .unwrap_or("Read-only external tool");
            let full_desc = format!("[{}] {}", self.label, truncate_str(desc, 260));
            let params = def
                .get("inputSchema")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}, "additionalProperties": false}));
            offered.push(OfferedTool {
                exposed_name: exp.clone(),
                server_id: self.id.clone(),
                tool_name: allowed_name.clone(),
                schema: json!({
                    "type": "function",
                    "function": {
                        "name": exp,
                        "description": full_desc,
                        "parameters": params
                    }
                }),
            });
        }
        guard.tools = offered.clone();
        guard.discovered = true;
        offered
    }
}

fn truncate_str(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_owned()
    } else {
        format!("{}...", &s[..s.floor_char_boundary(max)])
    }
}

fn bound_value(mut v: Value, max_bytes: usize) -> Value {
    if v.to_string().len() <= max_bytes {
        return v;
    }
    if let Some(obj) = v.as_object_mut() {
        // Trim large content strings (e.g. long note pages) first
        if let Some(content) = obj.get("content").and_then(Value::as_str).map(str::to_owned) {
            let cap = max_bytes.saturating_sub(512).max(1024);
            obj.insert("content".into(), json!(truncate_str(&content, cap)));
            obj.insert("truncated".into(), json!(true));
            if serde_json::to_string(obj).is_ok_and(|s| s.len() <= max_bytes) {
                return v;
            }
        }
        for key in ["events", "hits", "pages", "items"] {
            while obj
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|a| a.len() > 1)
            {
                if let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut) {
                    arr.pop();
                }
                obj.insert("truncated".into(), json!(true));
                if serde_json::to_string(obj).map_or(false, |s| s.len() <= max_bytes) {
                    return v;
                }
            }
        }
    }
    let s = v.to_string();
    json!({"truncated": true, "excerpt": truncate_str(&s, max_bytes.saturating_sub(64))})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_mcp_configs_and_traversal() {
        let dir = std::env::temp_dir().join(format!("fam-mcp-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("mcp.json"),
            r#"{"servers":[{"id":"notes","label":"Notes","url":"http://127.0.0.1:9","token_file":"../secret","tools":["search_notes"]}]}"#,
        )
        .unwrap();
        assert!(McpClients::open(Some(&dir)).is_err());

        fs::write(dir.join("tok.txt"), "abc123\n").unwrap();
        fs::write(
            dir.join("mcp.json"),
            r#"{"servers":[{"id":"notes","label":"Notes","url":"http://127.0.0.1:9","token_file":"tok.txt","scope":"memory","cue":"notes","tools":["search_notes","read_note"]}]}"#,
        )
        .unwrap();
        let clients = McpClients::open(Some(&dir)).unwrap().unwrap();
        assert_eq!(clients.cue_for("notes"), "notes");
        assert_eq!(exposed_name("notes", "search_notes"), "mcp_notes_search_notes");
        let _ = fs::remove_dir_all(&dir);
    }
}
