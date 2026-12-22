//! Side2 agent.v1 and separately credentialed workspace methods. The caller
//! owns confirmation and durable receipts. Never retry writes on a lost reply.
mod assistants;
pub use assistants::Assistants;
mod fleet;
pub use fleet::Fleet;
mod model;
mod observe;
mod questions;
mod replies;
pub use questions::{Choice, Question, Questions};
pub use replies::Replies;
mod workspace;
pub use workspace::Workspace;
#[cfg(test)]
mod tests;

use super::{Endpoint, PROTOCOL, protocol};
use anyhow::ensure;
use futures_util::SinkExt;
pub use model::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Problem {
    Invalid,
    Unsupported,
    Unavailable,
    Denied,
    Missing,
    Conflict,
    Uncertain,
}

impl Problem {
    /// Never include raw protocol errors, remote content or credentials.
    pub fn message(&self) -> &'static str {
        match self {
            Self::Invalid => "The Side2 request or response was invalid.",
            Self::Unsupported => "This Side2 host does not support the agent API.",
            Self::Unavailable => "I couldn't reach the requested Side2 host.",
            Self::Denied => "Side2 access to that action or target is disabled.",
            Self::Missing => "Side2 couldn't find that target or request.",
            Self::Conflict => "The Side2 target or request changed. Please check it again.",
            Self::Uncertain => {
                "I couldn't verify the Side2 action. Check Side2 before trying again."
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub space: String,
    pub tab: String,
    pub profile: Option<String>,
    /// Bind actions to these IDs as well as the displayed labels.
    pub restrict: Option<Restriction>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restriction {
    pub space_id: String,
    pub tab_id: String,
    pub session_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Deserialize)]
struct Config {
    url: String,
    host: String,
    #[serde(default)]
    peers: HashMap<String, String>,
    #[serde(default)]
    discover_peers: bool,
    #[serde(default)]
    defaults: HashMap<String, Destination>,
}

struct Routes {
    names: HashMap<String, String>,
    defaults: HashMap<String, Destination>,
}

impl Routes {
    fn new(config: Config) -> anyhow::Result<Self> {
        ensure!(config.peers.len() <= 64, "too many Side2 peers");
        let mut names = HashMap::new();
        let mut register = |alias: &str, host: &str| -> anyhow::Result<()> {
            ensure!(
                protocol::peer_id(alias) && protocol::peer_id(host),
                "invalid Side2 route"
            );
            let prev = names.insert(alias.to_ascii_lowercase(), host.to_string());
            ensure!(prev.is_none_or(|p| p == host), "ambiguous Side2 route");
            Ok(())
        };
        register(&config.host, &config.host)?;
        for (alias, host) in config.peers {
            register(&alias, &host)?;
            register(&host, &host)?;
        }
        let mut defaults = HashMap::new();
        for (alias, d) in config.defaults {
            if let Some(r) = &d.restrict {
                ensure!(
                    id(&r.space_id)
                        && id(&r.tab_id)
                        && r.session_id.as_deref().is_none_or(id)
                        && r.name.as_deref().is_none_or(label)
                        && r.name.is_some() == r.session_id.is_some(),
                    "invalid Side2 restriction"
                );
            }
            let Some(host) = names.get(&alias.to_ascii_lowercase()) else {
                anyhow::bail!("unknown default Side2 host")
            };
            ensure!(
                label(&d.space)
                    && label(&d.tab)
                    && d.profile.as_deref().is_none_or(protocol::peer_id),
                "invalid Side2 destination"
            );
            ensure!(
                defaults.insert(host.clone(), d).is_none(),
                "duplicate Side2 destination"
            );
        }
        Ok(Self { names, defaults })
    }
}

/// Mirror Side2's agent_text.hpp before offering confirmation. Do not
/// alter a message after review to fit these constraints.
pub fn valid_text(text: &str) -> bool {
    text.len() <= 2048
        && text
            .bytes()
            .next()
            .is_some_and(|c| !c.is_ascii() || c.is_ascii_alphanumeric())
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(c,
            '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200f}' |
            '\u{2028}'..='\u{202f}' | '\u{205f}'..='\u{206f}' | '\u{3000}' | '\u{feff}')
        })
}

pub struct Client {
    endpoint: Endpoint,
    routes: Routes,
    read_only: bool,
    discover_peers: bool,
}

impl Client {
    /// dispatch.json contains url, host (exact hub ID), optional peers
    /// {alias: peer ID}, and optional defaults {host: {space, tab, profile?}}.
    /// Missing configuration disables dispatch. Never borrow observer access.
    pub fn open(root: &Path) -> anyhow::Result<Option<Self>> {
        Self::load(root, "dispatch", false)
    }

    pub fn existing(root: &Path) -> anyhow::Result<Option<Self>> {
        Self::load(root, "existing", false)
    }

    /// Same endpoint fields as dispatch, with independent credentials.
    /// Even overprivileged observer tokens cannot send actions here.
    pub fn observe(root: &Path) -> anyhow::Result<Option<Self>> {
        Self::load(root, "observer", true)
    }

    fn load(root: &Path, name: &str, read_only: bool) -> anyhow::Result<Option<Self>> {
        let path = root.join(format!("{name}.json"));
        if !path.try_exists()? {
            return Ok(None);
        }
        let meta = fs::metadata(&path)?;
        ensure!(
            meta.is_file() && meta.len() <= 65536,
            "invalid Side2 configuration"
        );
        let config: Config = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid Side2 configuration"))?;
        let endpoint = Endpoint::load(
            &config.url,
            &root.join(format!("{name}.token")),
            &root.join(format!("{name}-ca.pem")),
            &config.host,
        )?;
        ensure!(
            !config.discover_peers || (read_only && config.peers.is_empty()),
            "peer discovery requires a read-only observer with no fixed peers"
        );
        Ok(Some(Self {
            discover_peers: config.discover_peers,
            endpoint,
            routes: Routes::new(config)?,
            read_only,
        }))
    }

    pub fn host(&self) -> &str {
        &self.endpoint.host
    }

    pub fn host_names(&self) -> impl Iterator<Item = (&str, &str)> {
        self.routes
            .names
            .iter()
            .map(|(name, host)| (name.as_str(), host.as_str()))
    }

    pub fn destination(&self, host: &str) -> Option<&Destination> {
        self.routes.defaults.get(host)
    }

    pub async fn snapshot(&self, host: &str) -> Result<Snapshot, Problem> {
        let value = self.call(host, json!({"type":"agent.snapshot"})).await?;
        Snapshot::parse(host, value)
    }

    pub async fn launch(
        &self,
        host: &str,
        epoch: &str,
        space_id: &str,
        tab_id: &str,
        profile_id: &str,
        request_id: &str,
    ) -> Result<Receipt, Problem> {
        if !id(epoch)
            || !id(space_id)
            || !id(tab_id)
            || !protocol::peer_id(profile_id)
            || !opaque(request_id)
        {
            return Err(Problem::Invalid);
        }
        let value = self
            .call(
                host,
                json!({
                    "type":"agent.launch", "epoch":epoch, "space_id":space_id,
                    "tab_id":tab_id, "profile_id":profile_id, "request_id":request_id
                }),
            )
            .await?;
        for (key, expected) in [
            ("method", "agent.launch"),
            ("epoch", epoch),
            ("space_id", space_id),
            ("tab_id", tab_id),
            ("profile_id", profile_id),
        ] {
            if value.get(key).is_some_and(|v| v != expected) {
                return Err(Problem::Uncertain);
            }
        }
        Receipt::parse(host, request_id, Some("launched"), None, value)
    }

    pub async fn message(
        &self,
        host: &str,
        epoch: &str,
        session_id: &str,
        session_ref: &str,
        text: &str,
        request_id: &str,
    ) -> Result<Receipt, Problem> {
        if !id(epoch)
            || !id(session_id)
            || !opaque(session_ref)
            || !opaque(request_id)
            || !valid_text(text)
        {
            return Err(Problem::Invalid);
        }
        let value = self
            .call(
                host,
                json!({
                    "type":"agent.message", "epoch":epoch, "session_id":session_id,
                    "session_ref":session_ref, "text":text, "request_id":request_id
                }),
            )
            .await?;
        if value.get("method").is_some_and(|v| v != "agent.message")
            || value.get("epoch").is_some_and(|v| v != epoch)
        {
            return Err(Problem::Uncertain);
        }
        Receipt::parse(
            host,
            request_id,
            Some("submitted"),
            Some((session_id, session_ref)),
            value,
        )
    }

    pub async fn request_get(&self, host: &str, request_id: &str) -> Result<Receipt, Problem> {
        if !opaque(request_id) {
            return Err(Problem::Invalid);
        }
        let value = self
            .call(
                host,
                json!({
                    "type":"agent.request.get", "request_id":request_id
                }),
            )
            .await?;
        Receipt::parse(host, request_id, None, None, value)
    }

    async fn call(&self, host: &str, request: Value) -> Result<Value, Problem> {
        if !self.routes.names.values().any(|id| id == host) {
            return Err(Problem::Denied);
        }
        let write = match request["type"].as_str() {
            Some("agent.snapshot") => false,
            _ if self.read_only => return Err(Problem::Denied),
            Some("agent.request.get") => false,
            Some("agent.launch" | "agent.message") => true,
            _ => return Err(Problem::Invalid),
        };
        let mut socket = self
            .endpoint
            .connect()
            .await
            .map_err(|_| Problem::Unavailable)?;
        exchange(&mut socket, self.host(), host, request, write).await
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    hub: &str,
    host: &str,
    request: Value,
    write: bool,
) -> Result<Value, Problem> {
    handshake(socket, hub).await?;
    rpc(socket, hub, host, request, write).await
}

async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    hub: &str,
) -> Result<Value, Problem> {
    let welcome = timeout(Duration::from_secs(3), protocol::receive(socket))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(Problem::Unavailable)?;
    if welcome["type"] != "welcome" || welcome["protocol"] != PROTOCOL || welcome["peer_id"] != hub
    {
        return Err(Problem::Invalid);
    }
    if !welcome["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|c| c == "agent.v1"))
    {
        return Err(Problem::Unsupported);
    }

    Ok(welcome)
}

async fn rpc<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    hub: &str,
    host: &str,
    mut request: Value,
    write: bool,
) -> Result<Value, Problem> {
    // RPC IDs are independent of the stable
    // caller-supplied request_id which Side2 persists for deduplication.
    let rpc = uuid::Uuid::new_v4().as_u64_pair().0.to_string();
    request["id"] = json!(rpc);
    if host != hub {
        request["host"] = json!(host);
    }
    let lost = if write {
        Problem::Uncertain
    } else {
        Problem::Unavailable
    };
    timeout(Duration::from_secs(8), async {
        socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|_| lost)?;
        loop {
            let mut reply = protocol::receive(socket).await.map_err(|_| lost)?;
            if reply["type"] == "event" {
                continue;
            }
            if reply["type"] != "response" || reply["id"] != rpc {
                return Err(lost);
            }
            return match reply["ok"].as_bool() {
                Some(true) => Ok(reply["payload"].take()),
                Some(false) => Err(match reply["error"]["code"].as_str() {
                    Some("permission_denied" | "not_ready" | "stale_target") => Problem::Denied,
                    Some("invalid") => Problem::Invalid,
                    Some("not_found" | "request_unknown") => Problem::Missing,
                    Some("revision_conflict" | "request_conflict") => Problem::Conflict,
                    Some("unsupported") => Problem::Unsupported,
                    _ => lost,
                }),
                None => Err(lost),
            };
        }
    })
    .await
    .map_err(|_| lost)?
}
