//! Read-only observer. One authenticated socket follows each configured
//! host's independent cursor. The published projection is coalesced: it
//! describes current state rather than replaying historical prompts.
use super::super::{Agent, Identity, Observer, Snapshot as View, TTL};
use super::{Client, Problem, Snapshot, handshake, id, protocol, rpc};
use anyhow::ensure;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    time::{MissedTickBehavior, interval, sleep, timeout},
};
use tokio_tungstenite::WebSocketStream;

type Updates = watch::Sender<Option<View>>;

impl Client {
    pub fn start(self) -> anyhow::Result<Observer> {
        ensure!(
            self.read_only,
            "use observer credentials for Side2 observation"
        );
        let mut peers = vec![Peer::new(self.host())];
        for host in self.routes.names.values().collect::<BTreeSet<_>>() {
            if host != self.host() {
                peers.push(Peer::new(host));
            }
        }
        let (updates, current) = watch::channel(None);
        let worker = tokio::spawn(async move {
            let mut retry = 1;
            loop {
                let started = Instant::now();
                if let Ok(socket) = self.endpoint.connect().await
                    && follow(
                        socket,
                        self.host(),
                        &mut peers,
                        &updates,
                        self.discover_peers,
                    )
                    .await
                    .is_ok()
                {
                    continue;
                }
                updates.send_replace(None);
                if started.elapsed() >= TTL {
                    retry = 1;
                }
                sleep(Duration::from_secs(retry)).await;
                retry = (retry * 2).min(60);
            }
        });
        Ok(Observer { current, worker })
    }
}

#[derive(Deserialize)]
struct Page {
    host: String,
    epoch: String,
    daemon_id: String,
    cursor: String,
    reset: bool,
    more: bool,
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    cursor: String,
    kind: String,
}

fn cursor(value: &str) -> Result<u64, Problem> {
    if value != "0" && !id(value) {
        return Err(Problem::Invalid);
    }
    value.parse().map_err(|_| Problem::Invalid)
}

#[derive(Default)]
struct Peer {
    host: String,
    epoch: String,
    daemon: String,
    after: Option<u64>,
    reset: Option<String>,
    resync: bool,
    agents: Vec<Agent>,
}

impl Peer {
    fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            ..Self::default()
        }
    }

    fn invalidate(&mut self) {
        // Even an overflow in the same daemon epoch breaks continuity.
        // Keep this identity across reconnects so a prior watch can never
        // fire on state observed after the gap.
        self.reset = Some(uuid::Uuid::new_v4().to_string());
        self.after = None;
        self.agents.clear();
    }

    fn install(&mut self, s: Snapshot, drained: Option<u64>) -> Result<(), Problem> {
        let at = cursor(&s.cursor)?;
        if s.host != self.host {
            return Err(Problem::Invalid);
        }
        if drained
            .is_some_and(|last| at < last || s.epoch != self.epoch || s.daemon_id != self.daemon)
        {
            self.invalidate();
            return Err(Problem::Invalid);
        }
        if self.epoch != s.epoch || self.daemon != s.daemon_id {
            self.reset = None;
        }
        let mut boot = format!("{}/{}", s.daemon_id, s.epoch);
        if let Some(nonce) = &self.reset {
            boot.push('/');
            boot.push_str(nonce);
        }
        let agents = project(&s, &self.host, &boot)?;
        self.epoch = s.epoch;
        self.daemon = s.daemon_id;
        self.agents = agents;
        self.resync = false;
        // A layout refresh can race the next transition. Never jump over
        // intervening events by adopting its newer cursor mid-stream.
        self.after = drained.or(Some(at));
        Ok(())
    }

    async fn refresh<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        socket: &mut WebSocketStream<S>,
        hub: &str,
    ) -> Result<(), Problem> {
        let mut drained = None;
        if let Some(mut after) = self.after {
            let mut changed = self.resync;
            // The daemon's history holds 1024 entries, 128 per page.
            for _ in 0..16 {
                let value = rpc(
                    socket,
                    hub,
                    &self.host,
                    json!({
                        "type":"agent.watch","epoch":self.epoch,"after":after.to_string()
                    }),
                    false,
                )
                .await?;
                let page: Page = serde_json::from_value(value).map_err(|_| Problem::Invalid)?;
                if page.host != self.host {
                    return Err(Problem::Invalid);
                }
                if page.reset || page.epoch != self.epoch || page.daemon_id != self.daemon {
                    self.invalidate();
                    break;
                }
                let end = cursor(&page.cursor)?;
                if end < after || page.events.len() > 128 || (page.more && end == after) {
                    return Err(Problem::Invalid);
                }
                for item in page.events {
                    let next = cursor(&item.cursor)?;
                    if next <= after
                        || next > end
                        || !matches!(
                            item.kind.as_str(),
                            "created"
                                | "updated"
                                | "workspace"
                                | "detached"
                                | "replaced"
                                | "removed"
                                | "exited"
                        )
                    {
                        return Err(Problem::Invalid);
                    }
                    // Treat events as invalidations only. Never replay an
                    // old state as live, especially a request for input.
                    changed = true;
                    after = next;
                }
                after = end;
                if !page.more {
                    if !changed {
                        self.after = Some(after);
                        return Ok(());
                    }
                    drained = Some(after);
                    break;
                }
            }
            if self.after.is_some() && drained.is_none() {
                self.invalidate();
            }
        }
        let value = rpc(
            socket,
            hub,
            &self.host,
            json!({"type":"agent.snapshot"}),
            false,
        )
        .await?;
        self.install(Snapshot::parse(&self.host, value)?, drained)
    }
}

// Direct prompt checks and the coalesced observer must agree on identities,
// including when a direct host has a different peer ID at the hub.
pub(super) fn project(s: &Snapshot, label: &str, boot: &str) -> Result<Vec<Agent>, Problem> {
    let mut agents = vec![];
    for session in s.sessions.iter().cloned() {
        if session.harness.is_empty() && matches!(session.state.as_str(), "unknown" | "exited") {
            continue;
        }
        let Some(space) = s.spaces.iter().find(|v| v.space_id == session.space_id) else {
            return Err(Problem::Invalid);
        };
        let Some(tab) = s.tabs.iter().find(|v| v.tab_id == session.tab_id) else {
            return Err(Problem::Invalid);
        };
        let name = if session.name.is_empty() {
            tab.title.clone()
        } else {
            session.name
        };
        if name.is_empty() || space.name.is_empty() || tab.title.is_empty() {
            continue;
        }
        let state = if session.needs_input && session.alive {
            "blocked".into()
        } else {
            session.state
        };
        agents.push(Agent {
            identity: Identity {
                peer: label.to_owned(),
                daemon_id: boot.to_owned(),
                session_id: format!(
                    "{}/{}/{}",
                    session.session_id,
                    session.session_ref,
                    session.round_id.as_deref().unwrap_or("")
                ),
            },
            host: label.to_owned(),
            project: space.name.clone(),
            tab: tab.title.clone(),
            tab_id: tab.tab_id.clone(),
            task: name,
            state,
            harness: session.harness,
            round_end: (session.alive
                && !session.needs_input
                && session.round_id.is_some()
                && session.round_state.as_deref() == Some("ended"))
            .then(|| {
                session
                    .outcome
                    .filter(|_| session.round_source.as_deref() == Some("reported"))
                    .unwrap_or_else(|| "ended".into())
            }),
        });
    }
    Ok(agents)
}

fn refresh_routes(
    peers: &mut Vec<Peer>,
    hub: &str,
    hello: &serde_json::Value,
) -> Result<(), Problem> {
    let items = hello["agent_hosts"]
        .as_array()
        .filter(|a| a.len() <= 64)
        .ok_or(Problem::Invalid)?;
    let mut fresh = BTreeSet::new();
    for row in items {
        if row["connected"] == true && row["supported"] == true {
            let name = row["host"]
                .as_str()
                .filter(|s| protocol::peer_id(s))
                .ok_or(Problem::Invalid)?;
            if !fresh.insert(name) {
                return Err(Problem::Invalid);
            }
        }
    }
    if !fresh.contains(hub) {
        return Err(Problem::Denied);
    }
    peers.retain(|p| fresh.contains(&p.host.as_str()));
    for host in fresh {
        if !peers.iter().any(|p| p.host == host) {
            peers.push(Peer::new(host))
        }
    }
    Ok(())
}

async fn follow<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    hub: &str,
    peers: &mut Vec<Peer>,
    updates: &Updates,
    discover: bool,
) -> Result<(), Problem> {
    let hello = handshake(&mut socket, hub).await?;
    if discover {
        refresh_routes(peers, hub, &hello)?
    }
    let refresh_deadline = Instant::now() + Duration::from_secs(90);
    for peer in &mut *peers {
        peer.resync = true;
    }
    let mut ticks = interval(Duration::from_secs(3));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _=ticks.tick()=>{},
            msg=protocol::receive(&mut socket)=>{
                if msg.map_err(|_|Problem::Unavailable)?["type"] != "event" {
                    return Err(Problem::Invalid);
                }
                continue;
            }
        }
        timeout(Duration::from_secs(10), async {
            let mut view = View {
                hosts: vec![],
                agents: vec![],
                at: Instant::now(),
            };
            for peer in &mut *peers {
                if let Err(e) = peer.refresh(&mut socket, hub).await {
                    peer.resync = true;
                    if peer.host == hub {
                        return Err(e);
                    }
                    // Keep the last drained cursor for the next poll, never
                    // publish the old state of a missing peer.
                    continue;
                }
                if view.agents.len() + peer.agents.len() > 256 {
                    return Err(Problem::Invalid);
                }
                view.hosts.push(peer.host.clone());
                view.agents.extend(peer.agents.iter().cloned());
            }
            updates.send_replace(Some(view));
            Ok(())
        })
        .await
        .map_err(|_| Problem::Unavailable)??;
        // Discovery is published in welcome only. Reconnect periodically,
        // retaining each peer's consumed cursor across successful refreshes.
        if discover && Instant::now() >= refresh_deadline {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Socket, snapshot, sockets, write};
    use super::*;
    use serde_json::Value;

    #[test]
    fn discovery_keeps_only_connected_capable_peers_and_retains_cursors() {
        let mut peers = vec![Peer::new("hub"), Peer::new("lab")];
        peers[1].after = Some(9);
        let v = json!({"agent_hosts":[
            {"host":"hub","connected":true,"supported":true},
            {"host":"lab","connected":true,"supported":true},
            {"host":"old","connected":true,"supported":false},
            {"host":"gone","connected":false,"supported":true},
            {"host":"new","connected":true,"supported":true}
        ]});
        refresh_routes(&mut peers, "hub", &v).unwrap();
        assert_eq!(peers.len(), 3);
        assert_eq!(peers[1].after, Some(9));
        assert_eq!(peers[2].host, "new");
        assert!(refresh_routes(&mut peers, "unexpected", &v).is_err());
    }

    async fn answer(ws: &mut Socket, after: Option<&str>, value: Value) {
        let req = protocol::receive(ws).await.unwrap();
        let mut expected = match after {
            Some(cursor) => json!({"type":"agent.watch","after":cursor,"epoch":"80"}),
            None => json!({"type":"agent.snapshot"}),
        };
        expected["host"] = json!("peer-f0af");
        expected["id"] = req["id"].clone();
        assert_eq!(req, expected);
        write(
            ws,
            json!({"type":"response","ok":true,"id":req["id"],"payload":value}),
        )
        .await;
    }

    fn page(cursor: &str) -> Value {
        json!({"host":"peer-f0af","daemon_id":"22","epoch":"80","cursor":cursor,
            "reset":false,"more":false,"events":[]})
    }

    #[tokio::test]
    async fn coalesces_deltas_without_jumping_the_cursor_and_resets_continuity() {
        let mut peer = Peer::new("peer-f0af");
        let (mut client, mut server) = sockets().await;
        let fixture = async {
            answer(&mut server, None, snapshot()).await;
            let mut p = page("2");
            p["more"] = json!(true);
            p["events"] = json!([{"cursor":"2","kind":"workspace"}]);
            answer(&mut server, Some("0"), p).await;
            let mut p = page("4");
            p["events"] = json!([{"cursor":"4","kind":"updated"}]);
            answer(&mut server, Some("2"), p).await;
            let mut revised = snapshot();
            revised["cursor"] = json!("7");
            revised["sessions"][0]["round_id"] = json!("8");
            revised["sessions"][0]["needs_input"] = json!(true);
            answer(&mut server, None, revised).await;
            answer(&mut server, Some("4"), page("9")).await;
            let mut reset = page("1200");
            reset["reset"] = json!(true);
            answer(&mut server, Some("9"), reset).await;
            let mut revised = snapshot();
            revised["cursor"] = json!("1200");
            answer(&mut server, None, revised.clone()).await;
            answer(&mut server, Some("1200"), page("1200")).await;
            answer(&mut server, None, revised).await;
        };
        let read = async {
            peer.refresh(&mut client, "hub").await.unwrap();
            let old = peer.agents[0].identity.clone();
            assert_eq!(old.daemon_id, "22/80");
            assert_eq!(old.session_id, "18446744073709551615/80.1/3");
            peer.refresh(&mut client, "hub").await.unwrap();
            assert_eq!(peer.after, Some(4));
            assert_eq!(peer.agents[0].state, "blocked");
            assert_ne!(peer.agents[0].identity.session_id, old.session_id);
            peer.refresh(&mut client, "hub").await.unwrap();
            assert_eq!(peer.after, Some(9));
            peer.refresh(&mut client, "hub").await.unwrap();
            let new = peer.agents[0].identity.clone();
            assert_ne!(old.daemon_id, new.daemon_id);
            assert_eq!(old.session_id, new.session_id);
            peer.resync = true;
            peer.refresh(&mut client, "hub").await.unwrap();
            assert_eq!(peer.agents[0].identity, new);
        };
        tokio::join!(fixture, read);
    }

    #[tokio::test]
    async fn invalid_page_never_advances_cursor() {
        let mut peer = Peer::new("peer-f0af");
        peer.install(Snapshot::parse("peer-f0af", snapshot()).unwrap(), None)
            .unwrap();
        let (mut client, mut server) = sockets().await;
        for (field, value) in [
            ("host", json!("other")),
            ("more", json!(true)),
            ("events", json!([{"cursor":"1","kind":"created"}])),
        ] {
            let mut bad = page("0");
            bad[field] = value;
            let ((), r) = tokio::join!(
                answer(&mut server, Some("0"), bad),
                peer.refresh(&mut client, "hub")
            );
            assert_eq!(r, Err(Problem::Invalid));
            assert_eq!(peer.after, Some(0));
        }
    }
}
