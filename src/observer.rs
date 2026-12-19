//! Optional Side2 v2 observer. The existing lightweight activity feed keeps
//! serving general questions and pending-input counts. This connection adds
//! host, daemon, tab and session identity for named lookups and watches.
//!
//! Grant workspace:read and term:meta on the hub. For peer snapshots add
//! fleet:read and fleet:route. The network protocol exposes agent state on
//! terminal.list. Its agent.list method requires local desktop credentials.
//! No terminal attachment, transcript, prompt, input or control operations.
//! A transition to idle is an observation, never proof of successful work.

pub mod agent_api;
mod protocol;

use anyhow::{Result, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::watch,
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};
use tokio_tungstenite::{
    client_async_with_config,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderValue, header},
        protocol::WebSocketConfig,
    },
};

const PROTOCOL: &str = "side2.v2";
const MAX_FRAME: usize = 2 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(18);

/// A session number alone can be reused by a peer or a restarted daemon.
/// Side2 creates a new random daemon ID at each boot. Preserve decimal IDs
/// as strings throughout to avoid loss of precision in a browser.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Identity {
    pub peer: String,
    pub daemon_id: String,
    pub session_id: String,
}

/// Internal projection. Use labels for display, identity for matching.
/// `state` is working, blocked, idle, exited or unknown. `harness` is empty
/// for unrecognized agent software. No terminal contents or raw details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Agent {
    pub identity: Identity,
    pub host: String,
    pub project: String,
    pub tab: String,
    pub tab_id: String,
    pub task: String,
    pub state: String,
    pub harness: String,
    pub round_end: Option<String>,
}

#[derive(Clone)]
pub struct Snapshot {
    /// Only peers with an authenticated, successful metadata read.
    pub hosts: Vec<String>,
    pub agents: Vec<Agent>,
    at: Instant,
}

impl Snapshot {
    pub fn fresh(&self) -> bool {
        self.at.elapsed() < TTL
    }
}

pub struct Observer {
    current: watch::Receiver<Option<Snapshot>>,
    worker: JoinHandle<()>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Observer {
    pub fn open(root: Option<&Path>) -> Result<Option<Self>> {
        let Some(root) = root else { return Ok(None) };
        let config = root.join("observer.json");
        if !config.try_exists()? {
            return Ok(None);
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Config {
            url: String,
            host: String,
            #[serde(default)]
            use_agent_api: bool,
            peers: Option<serde_json::Value>,
            #[serde(default)]
            discover_peers: bool,
        }
        let c: Config = serde_json::from_slice(&fs::read(config)?)?;
        if c.use_agent_api {
            return agent_api::Client::observe(root)?
                .map(agent_api::Client::start)
                .transpose();
        }
        ensure!(
            !c.discover_peers && c.peers.is_none(),
            "explicit peer routes require the Side2 agent API"
        );
        Self::start(
            &c.url,
            &root.join("observer.token"),
            &root.join("observer-ca.pem"),
            &c.host,
        )
        .map(Some)
    }
    /// Connect in the background. Host must be the hub's expected Side2
    /// peer ID, which may differ from the DNS name on its TLS certificate.
    pub fn start(url: &str, token_file: &Path, ca_file: &Path, host: &str) -> Result<Self> {
        let endpoint = Endpoint::load(url, token_file, ca_file, host)?;
        let (updates, current) = watch::channel(None);
        let worker = tokio::spawn(async move {
            let mut retry = 1;
            loop {
                let started = Instant::now();
                let _ = endpoint.follow(&updates).await;
                updates.send_replace(None);
                if started.elapsed() >= TTL {
                    retry = 1;
                }
                sleep(Duration::from_secs(retry)).await;
                retry = (retry * 2).min(60);
            }
        });
        Ok(Self { current, worker })
    }

    /// Unavailable on disconnect, unexpected identity, or missed refresh.
    pub fn snapshot(&self) -> Option<Snapshot> {
        self.subscribe()
            .borrow()
            .as_ref()
            .filter(|s| s.fresh())
            .cloned()
    }

    /// Coalesced snapshots, including a None on disconnect. Consumers
    /// must check freshness and never treat a missing agent as completion.
    pub fn subscribe(&self) -> watch::Receiver<Option<Snapshot>> {
        self.current.clone()
    }
}

struct Endpoint {
    url: Url,
    host: String,
    auth: HeaderValue,
    tls: TlsConnector,
}

fn parse_url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)?;
    ensure!(
        url.scheme() == "wss"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/v2"
            && url.port() != Some(0),
        "expected a Side2 wss endpoint ending in /v2"
    );
    Ok(url)
}

impl Endpoint {
    fn load(url: &str, token_file: &Path, ca_file: &Path, host: &str) -> Result<Self> {
        let url = parse_url(url)?;
        ensure!(protocol::peer_id(host), "invalid Side2 peer ID");
        let meta = fs::metadata(token_file)?;
        ensure!(
            meta.is_file() && meta.len() <= 256,
            "invalid Side2 token file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                meta.permissions().mode() & 0o077 == 0,
                "Side2 token must be owner-only"
            );
        }
        let secret = fs::read_to_string(token_file)?;
        let token = secret.trim();
        ensure!(
            token.starts_with("s2t_")
                && token.len() >= 32
                && token.bytes().all(|b| b.is_ascii_graphic()),
            "invalid Side2 credential"
        );
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))?;
        auth.set_sensitive(true);
        // Only the configured CA, with normal chain, name and expiry checks.
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(&fs::read(ca_file)?) {
            roots.add(cert?)?;
        }
        ensure!(!roots.is_empty(), "missing Side2 CA");
        // Use the same ring provider as the HTTPS server and REST client.
        #[allow(
            deprecated,
            reason = "rustls 0.23 ring provider remains supported for classical TLS"
        )]
        let tls = ClientConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            url,
            host: host.into(),
            auth,
            tls: TlsConnector::from(Arc::new(tls)),
        })
    }

    // Never propagate HTTP errors, raw WebSocket frames or credentials into
    // logs. A failed upgrade always drops the connection. No redirects.
    async fn follow(&self, updates: &watch::Sender<Option<Snapshot>>) -> Result<(), ()> {
        protocol::follow(self.connect().await?, &self.host, updates).await
    }

    async fn connect(
        &self,
    ) -> Result<tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>, ()>
    {
        timeout(Duration::from_secs(5), async {
            let host = self.url.host_str().ok_or(())?.trim_matches(['[', ']']);
            let name = ServerName::try_from(host.to_owned()).map_err(|_| ())?;
            let tcp = TcpStream::connect((host, self.url.port().unwrap_or(443)))
                .await
                .map_err(|_| ())?;
            let tls = self.tls.connect(name, tcp).await.map_err(|_| ())?;
            let mut request = self.url.as_str().into_client_request().map_err(|_| ())?;
            let headers = request.headers_mut();
            headers.insert(
                header::SEC_WEBSOCKET_PROTOCOL,
                HeaderValue::from_static(PROTOCOL),
            );
            headers.insert(header::AUTHORIZATION, self.auth.clone());
            let cfg = WebSocketConfig::default()
                .max_frame_size(Some(MAX_FRAME))
                .max_message_size(Some(MAX_FRAME));
            let (socket, response) = client_async_with_config(request, tls, Some(cfg))
                .await
                .map_err(|_| ())?;
            if response
                .headers()
                .get(header::SEC_WEBSOCKET_PROTOCOL)
                .and_then(|v| v.to_str().ok())
                != Some(PROTOCOL)
            {
                return Err(());
            }
            Ok(socket)
        })
        .await
        .map_err(|_| ())?
    }
}

#[cfg(test)]
mod tests;
