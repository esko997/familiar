//! Dedicated read-only access to SIDE2's authenticated fleet. Routes come
//! exclusively from the hub. No direct action credential or raw terminal API
//! is available here, and this type never accepts a model-supplied request.
use super::*;
use crate::observer::Agent;
use std::sync::RwLock;

pub struct Fleet {
    hub: Endpoint,
    routes: RwLock<Vec<(String, bool)>>,
}

fn routes(hello: &Value, hub: &str) -> Result<Vec<(String, bool)>, Problem> {
    let hosts = hello["agent_hosts"]
        .as_array()
        .filter(|items| (1..=64).contains(&items.len()))
        .ok_or(Problem::Invalid)?;
    let mut out = Vec::with_capacity(hosts.len());
    for row in hosts {
        let host = row["host"]
            .as_str()
            .filter(|s| protocol::peer_id(s))
            .ok_or(Problem::Invalid)?;
        let connected = row["connected"].as_bool().ok_or(Problem::Invalid)?;
        let supported = row["supported"].as_bool().ok_or(Problem::Invalid)?;
        if out.iter().any(|(name, _)| name == host) {
            return Err(Problem::Invalid);
        }
        out.push((host.to_owned(), connected && supported));
    }
    if !out.iter().any(|(name, ready)| name == hub && *ready) {
        return Err(Problem::Denied);
    }
    // Prefer the direct identity over a loopback peer to the same daemon.
    out.sort_by(|a, b| (a.0 != hub, &a.0).cmp(&(b.0 != hub, &b.0)));
    Ok(out)
}

impl Fleet {
    pub fn open(root: &Path) -> anyhow::Result<Self> {
        let cfg: Config = serde_json::from_slice(&fs::read(root.join("observer.json"))?)?;
        ensure!(
            cfg.discover_peers && cfg.peers.is_empty(),
            "fleet awareness needs a discovering SIDE2 observer"
        );
        let hub = Endpoint::load(
            &cfg.url,
            &root.join("awareness.token"),
            &root.join("observer-ca.pem"),
            &cfg.host,
        )?;
        Ok(Self {
            hub,
            routes: RwLock::default(),
        })
    }

    pub async fn discover(&self) -> Result<Vec<(String, bool)>, Problem> {
        let mut ws = self.hub.connect().await.map_err(|_| Problem::Unavailable)?;
        let hello = handshake(&mut ws, &self.hub.host).await?;
        let current = routes(&hello, &self.hub.host)?;
        *self.routes.write().map_err(|_| Problem::Unavailable)? = current.clone();
        Ok(current)
    }

    pub fn members(&self) -> Vec<String> {
        self.routes
            .read()
            .map(|v| v.iter().map(|(h, _)| h.clone()).collect())
            .unwrap_or_default()
    }

    fn check(&self, host: &str) -> Result<(), Problem> {
        if self
            .routes
            .read()
            .is_ok_and(|v| v.iter().any(|(h, ok)| *ok && h == host))
        {
            Ok(())
        } else {
            Err(Problem::Denied)
        }
    }

    pub async fn inspect(&self, host: &str) -> Result<Vec<(Agent, Vec<Question>)>, Problem> {
        self.check(host)?;
        Questions::routed(&self.hub, host).await
    }

    pub async fn report(&self, agent: &Agent) -> Result<Option<String>, Problem> {
        self.check(&agent.host)?;
        let data = replies::read_session(&self.hub, &agent.host, agent, true).await?;
        replies::report(&data, agent.state != "idle")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fleet_directory_distinguishes_unverified_from_absent() {
        let mut hello = json!({"agent_hosts":[
            {"host":"remote","connected":true,"supported":true},
            {"host":"old","connected":true,"supported":false},
            {"host":"sleep","connected":false,"supported":false},
            {"host":"hub","connected":true,"supported":true}
        ]});
        assert_eq!(
            routes(&hello, "hub").unwrap(),
            vec![
                ("hub".into(), true),
                ("old".into(), false),
                ("remote".into(), true),
                ("sleep".into(), false)
            ]
        );
        assert!(routes(&hello, "other").is_err());
        for bad in [json!("hub"), json!("../../file"), json!(true)] {
            hello["agent_hosts"][0]["host"] = bad;
            assert!(routes(&hello, "hub").is_err());
        }
    }
}
