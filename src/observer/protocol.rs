//! Read a full baseline on each connection and reconcile periodically.
//! Partial status events never extend the lifetime of a snapshot.
use super::{Agent, Identity, PROTOCOL, Snapshot};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    time::{MissedTickBehavior, interval, timeout},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

type Result<T> = std::result::Result<T, ()>;
type Updates = watch::Sender<Option<Snapshot>>;
const PERIOD: Duration = Duration::from_secs(6);
const DEADLINE: Duration = Duration::from_secs(8);

pub(super) fn peer_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn label<'a>(v: &'a Value, fallback: &'a str) -> &'a str {
    v.as_str()
        .filter(|s| {
            (1..=64).contains(&s.len())
                && s.trim() == *s
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._+-()".contains(&b))
        })
        .unwrap_or(fallback)
}

fn id(v: &Value) -> Result<&str> {
    let s = v.as_str().ok_or(())?;
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) || s.parse::<u64>().is_err() {
        return Err(());
    }
    Ok(s)
}

fn state(v: &Value) -> &'static str {
    if v["alive"] == false {
        return "exited";
    }
    match v["agent_state"].as_str() {
        Some("working") => "working",
        Some("idle") => "idle",
        Some("blocked") => "blocked",
        Some("exited") => "exited",
        _ => "unknown",
    }
}

fn items(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .filter(|a| a.len() <= 2048)
        .map(Vec::as_slice)
        .ok_or(())
}

// Workspace replies contain unrelated paths, launch data and mutable labels.
// Project only the allowlisted fields and release the full response before
// requesting terminal metadata.
struct Pane {
    project: String,
    tab: String,
    tab_id: String,
    task: String,
}

fn panes(v: &Value) -> Result<HashMap<String, Pane>> {
    let mut projects = HashMap::new();
    for space in items(&v["spaces"])? {
        if projects
            .insert(id(&space["space_id"])?, label(&space["name"], "Project"))
            .is_some()
        {
            return Err(());
        }
    }
    let mut panes = HashMap::new();
    for tab in items(&v["tabs"])? {
        let project = *projects.get(id(&tab["space_id"])?).ok_or(())?;
        let title = label(&tab["title"], project);
        for shell in items(&tab["shells"])? {
            if shell["kind"] != "terminal" || shell["session_id"] == "0" {
                continue;
            }
            let sid = id(&shell["session_id"])?;
            let pane = Pane {
                project: project.into(),
                tab: title.into(),
                tab_id: id(&tab["tab_id"])?.into(),
                task: label(&shell["pane_name"], title).into(),
            };
            if panes.insert(sid.into(), pane).is_some() || panes.len() > 2048 {
                return Err(());
            }
        }
    }
    Ok(panes)
}

fn project(
    peer: &str,
    daemon: &str,
    mut panes: HashMap<String, Pane>,
    v: &Value,
) -> Result<Vec<Agent>> {
    let mut agents = vec![];
    let mut seen = HashSet::new();
    for term in items(&v["terminals"])? {
        let sid = id(&term["session_id"])?;
        if !seen.insert(sid) || term["host"] != peer || !term["alive"].is_boolean() {
            return Err(());
        }
        let Some(pane) = panes.remove(sid) else {
            continue;
        };
        let harness = term["harness"]
            .as_str()
            .filter(|h| matches!(*h, "codex" | "claude" | "agy" | "gemini"))
            .unwrap_or_default();
        let state = state(term);
        if harness.is_empty() && matches!(state, "unknown" | "exited") {
            continue;
        }
        agents.push(Agent {
            identity: Identity {
                peer: peer.into(),
                daemon_id: daemon.into(),
                session_id: sid.into(),
            },
            host: peer.into(),
            project: pane.project,
            tab: pane.tab,
            tab_id: pane.tab_id,
            task: pane.task,
            state: state.into(),
            harness: harness.into(),
            round_end: None,
        })
    }
    Ok(agents)
}

struct Hub {
    local: String,
    daemon: String,
    epoch: String,
    fleet: bool,
}

impl Hub {
    fn welcome(v: &Value, expected: &str) -> Result<Self> {
        if v["type"] != "welcome" || v["protocol"] != PROTOCOL || v["peer_id"] != expected {
            return Err(());
        }
        Ok(Self {
            local: expected.into(),
            daemon: id(&v["daemon_id"])?.into(),
            epoch: id(&v["epoch"])?.into(),
            fleet: !items(&v["hosts"])?.is_empty(),
        })
    }

    fn peers(&self, v: &Value) -> Result<Vec<(String, String)>> {
        if v["local"] != self.local {
            return Err(());
        }
        let mut peers = vec![];
        let mut seen = HashSet::new();
        for h in items(&v["hosts"])? {
            if h["state"] != "connected" {
                continue;
            }
            let peer = h["id"].as_str().filter(|s| peer_id(s)).ok_or(())?;
            let daemon = id(&h["daemon_id"])?;
            if !seen.insert(peer) || seen.len() > 64 {
                return Err(());
            }
            if peer == self.local {
                if h["local"] != true || daemon != self.daemon {
                    return Err(());
                }
            } else {
                if h["local"] != false {
                    return Err(());
                }
                peers.push((peer.to_owned(), daemon.to_owned()));
            }
        }
        if !seen.contains(self.local.as_str()) {
            return Err(());
        }
        Ok(peers)
    }
}

struct Session<'a, S> {
    socket: WebSocketStream<S>,
    updates: &'a Updates,
    hub: Hub,
    serial: u64,
    daemons: HashMap<String, String>,
    pending: Vec<Agent>,
}

pub(super) async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
) -> Result<Value> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).map_err(|_| ()),
            // tungstenite queues the matching Pong automatically.
            Some(Ok(Message::Ping(_))) => socket.flush().await.map_err(|_| ())?,
            Some(Ok(Message::Pong(_))) => {}
            _ => return Err(()),
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Session<'_, S> {
    fn event(&mut self, v: &Value) -> Result<()> {
        if v["type"] != "event" || v["epoch"] != self.hub.epoch {
            return Err(());
        }
        let payload = &v["payload"];
        let peer = v["host"].as_str().ok_or(())?;
        if v["event"] == "fleet.updated" {
            if peer != self.hub.local {
                return Err(());
            }
            // A route changed under an outstanding read. Invalidate the
            // baseline, including any snapshots still in flight.
            if let Some(daemon) = payload["id"].as_str().and_then(|s| self.daemons.get(s))
                && (payload["state"] != "connected" || payload["daemon_id"] != *daemon)
            {
                return Err(());
            }
            return Ok(());
        }
        if !self.daemons.contains_key(peer) {
            return Ok(());
        }
        let state = match v["event"].as_str() {
            Some("terminal.exited") => "exited",
            Some("terminal.status")
                if payload.get("agent_state").is_some() || payload["alive"] == false =>
            {
                state(payload)
            }
            // Loss of a pane is not evidence of completion.
            Some("terminal.removed") => "",
            _ => return Ok(()),
        };
        let session = id(&payload["session_id"])?;
        // An event for the hub can arrive while a peer read is pending.
        // Apply it to both the published and the partially rebuilt view.
        let daemon = &self.daemons[peer];
        let apply = |agents: &mut Vec<Agent>| {
            let Some(index) = agents.iter().position(|a| {
                a.identity.peer == peer
                    && a.identity.session_id == session
                    && a.identity.daemon_id == *daemon
            }) else {
                return false;
            };
            if state.is_empty() {
                agents.remove(index);
            } else if state == agents[index].state {
                return false;
            } else {
                agents[index].state = state.into();
            }
            true
        };
        apply(&mut self.pending);
        self.updates
            .send_if_modified(|s| s.as_mut().is_some_and(|s| apply(&mut s.agents)));
        Ok(())
    }

    async fn read(&mut self, method: &str, peer: Option<&str>) -> Result<Option<Value>> {
        self.serial += 1;
        let tag = self.serial.to_string();
        let mut request = json!({"type":method,"id":tag});
        if let Some(p) = peer {
            request["host"] = json!(p)
        }
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|_| ())?;
        loop {
            let mut reply = receive(&mut self.socket).await?;
            if reply["type"] == "event" {
                self.event(&reply)?;
                continue;
            }
            if reply["type"] != "response" || reply["id"] != tag {
                return Err(());
            }
            if reply["ok"] == false {
                return Ok(None);
            }
            if reply["ok"] != true || peer.is_some_and(|p| reply["payload"]["host"] != p) {
                return Err(());
            }
            return Ok(Some(reply["payload"].take()));
        }
    }

    async fn refresh(&mut self) -> Result<()> {
        let mut current = Snapshot {
            at: Instant::now(),
            hosts: vec![],
            agents: vec![],
        };
        let mut peers = vec![(self.hub.local.clone(), self.hub.daemon.clone())];
        if self.hub.fleet {
            let fleet = self.read("fleet.status", None).await?.ok_or(())?;
            peers.extend(self.hub.peers(&fleet)?);
        }
        self.daemons = peers.iter().cloned().collect();
        for (peer, daemon) in peers {
            let target = Some(peer.as_str());
            let Some(ws) = self.read("workspace.get", target).await? else {
                continue;
            };
            let layout = panes(&ws)?;
            drop(ws);
            let Some(terms) = self.read("terminal.list", target).await? else {
                continue;
            };
            let agents = project(&peer, &daemon, layout, &terms)?;
            self.pending.extend(agents);
            current.hosts.push(peer);
        }
        current.agents = std::mem::take(&mut self.pending);
        if current.hosts.first() != Some(&self.hub.local) || current.agents.len() > 256 {
            return Err(());
        }
        self.updates.send_replace(Some(current));
        Ok(())
    }
}

pub(super) async fn follow<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    host: &str,
    updates: &Updates,
) -> Result<()> {
    let welcome = timeout(DEADLINE, receive(&mut socket))
        .await
        .map_err(|_| ())??;
    let hub = Hub::welcome(&welcome, host)?;
    drop(welcome);
    let mut session = Session {
        socket,
        updates,
        hub,
        serial: 0,
        daemons: HashMap::new(),
        pending: Vec::new(),
    };
    let mut ticks = interval(PERIOD);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=ticks.tick()=>timeout(DEADLINE,session.refresh()).await.map_err(|_|())??,
            v=receive(&mut session.socket)=>session.event(&v?)?,
        }
    }
}
