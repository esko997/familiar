//! Fixed workspace calls with a separate credential. The wire host and
//! executable must come from the operator's registry. No shell interpreter,
//! terminal input, general workspace editing or deletion.
use super::{Client, Endpoint, Problem, Snapshot, exchange, id, label, valid_text};
use anyhow::ensure;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    hosts: HashMap<String, Host>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    #[serde(default)]
    aliases: Vec<String>,
    cwd: String,
    executables: HashMap<String, String>,
}

pub struct Workspace {
    endpoint: Endpoint,
    policy: Policy,
    names: HashMap<String, String>,
    pub lock: tokio::sync::Mutex<()>,
}

impl Workspace {
    pub fn open(root: &Path, dispatch: Option<&Client>) -> anyhow::Result<Option<Self>> {
        let path = root.join("workspace.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            fs::metadata(&path)?.len() <= 65536,
            "invalid workspace policy"
        );
        let policy: Policy = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid workspace policy"))?;
        let api = dispatch.ok_or_else(|| anyhow::anyhow!("workspace requires dispatch"))?;
        ensure!(
            (1..=64).contains(&policy.hosts.len()),
            "invalid workspace hosts"
        );
        let mut names = HashMap::new();
        let absolute = |p: &str| {
            Path::new(p).is_absolute() && p.len() <= 1024 && !p.chars().any(char::is_control)
        };
        for (host, c) in &policy.hosts {
            ensure!(
                super::protocol::peer_id(host)
                    && c.aliases.len() <= 16
                    && absolute(&c.cwd)
                    && !c.executables.is_empty()
                    && c.executables.iter().all(|(h, p)| matches!(
                        h.as_str(),
                        "codex" | "claude" | "agy"
                    ) && absolute(p)
                        && Path::new(p).file_name().is_some_and(|f| f == h.as_str())),
                "invalid workspace launch configuration"
            );
            for alias in c.aliases.iter().chain(std::iter::once(host)) {
                ensure!(
                    super::protocol::peer_id(alias)
                        && names
                            .insert(alias.to_ascii_lowercase(), host.clone())
                            .is_none_or(|v| v == *host),
                    "ambiguous workspace host"
                );
            }
        }
        for (alias, host) in api.host_names() {
            if policy.hosts.contains_key(host) {
                ensure!(
                    names
                        .insert(alias.into(), host.into())
                        .is_none_or(|v| v == host),
                    "inconsistent Side2 host alias"
                );
            }
        }
        let endpoint = Endpoint::load(
            api.endpoint.url.as_str(),
            &root.join("workspace.token"),
            &root.join("dispatch-ca.pem"),
            api.host(),
        )?;
        Ok(Some(Self {
            endpoint,
            policy,
            names,
            lock: tokio::sync::Mutex::new(()),
        }))
    }

    pub fn names(&self) -> impl Iterator<Item = (&str, &str)> {
        self.names.iter().map(|(a, h)| (a.as_str(), h.as_str()))
    }
    pub fn cwd(&self, host: &str) -> Option<&str> {
        self.policy.hosts.get(host).map(|h| h.cwd.as_str())
    }
    pub fn supports(&self, host: &str, harness: &str) -> bool {
        self.policy
            .hosts
            .get(host)
            .is_some_and(|h| h.executables.contains_key(harness))
    }

    async fn call(&self, host: &str, req: Value) -> Result<Value, Problem> {
        if !self.policy.hosts.contains_key(host) {
            return Err(Problem::Denied);
        }
        let write = match req["type"].as_str() {
            Some("agent.snapshot") => false,
            Some(
                "space.create" | "tab.create" | "terminal.create" | "terminal.rename"
                | "tab.add_shell",
            ) => true,
            _ => return Err(Problem::Denied),
        };
        let mut socket = self
            .endpoint
            .connect()
            .await
            .map_err(|_| Problem::Unavailable)?;
        exchange(&mut socket, &self.endpoint.host, host, req, write).await
    }

    pub async fn snapshot(&self, host: &str) -> Result<Snapshot, Problem> {
        let data = self.call(host, json!({"type":"agent.snapshot"})).await?;
        Snapshot::parse(host, data)
    }

    pub async fn create_space(&self, host: &str, name: &str) -> Result<String, Problem> {
        if !label(name) {
            return Err(Problem::Invalid);
        }
        let data = self
            .call(
                host,
                json!({"type":"space.create","name":name,"cwd":self.cwd(host)}),
            )
            .await?;
        if data["name"] != name {
            return Err(Problem::Uncertain);
        }
        response_id(&data, "space_id")
    }

    pub async fn create_tab(
        &self,
        host: &str,
        space: &str,
        title: &str,
        shell: Option<(&str, &str)>,
    ) -> Result<String, Problem> {
        if !id(space) || !label(title) {
            return Err(Problem::Invalid);
        }
        let mut req = json!({"type":"tab.create","space_id":space,"title":title});
        if let Some((session, name)) = shell {
            if !id(session) || !label(name) {
                return Err(Problem::Invalid);
            }
            req["session_id"] = json!(session);
            req["pane_name"] = json!(name);
        }
        let data = self.call(host, req).await?;
        if data["space_id"] != space
            || data["title"] != title
            || shell.is_some_and(|(sid, _)| data["active_session_id"] != sid)
        {
            return Err(Problem::Uncertain);
        }
        response_id(&data, "tab_id")
    }

    pub async fn start(
        &self,
        host: &str,
        harness: &str,
        task: Option<&str>,
        tab: Option<(&str, &str)>,
    ) -> Result<String, Problem> {
        let target = self.policy.hosts.get(host).ok_or(Problem::Denied)?;
        let executable = target.executables.get(harness).ok_or(Problem::Denied)?;
        let mut args = vec![executable.as_str()];
        if let Some(text) = task {
            if !valid_text(text) {
                return Err(Problem::Invalid);
            }
            args.extend([
                if harness == "agy" {
                    "--prompt-interactive"
                } else {
                    "--"
                },
                text,
            ]);
        }
        let mut req =
            json!({"type":"terminal.create","cwd":target.cwd,"argv":args,"cols":100,"rows":30});
        if let Some((tid, name)) = tab {
            if !id(tid) || !label(name) {
                return Err(Problem::Invalid);
            }
            req["type"] = json!("tab.add_shell");
            req["tab_id"] = json!(tid);
            req["name"] = json!(name);
        }
        let data = self.call(host, req).await?;
        if tab.is_some_and(|(tid, name)| data["tab_id"] != tid || data["pane_name"] != name) {
            return Err(Problem::Uncertain);
        }
        response_id(&data, "session_id")
    }

    pub async fn name_launch(&self, host: &str, sid: &str, name: &str) -> Result<(), Problem> {
        if !id(sid) || !label(name) {
            return Err(Problem::Invalid);
        }
        let data = self
            .call(
                host,
                json!({"type":"terminal.rename","session_id":sid,"name":name}),
            )
            .await?;
        if data["session_id"] != sid || data["name"] != name {
            return Err(Problem::Uncertain);
        }
        Ok(())
    }
}

fn response_id(data: &Value, key: &str) -> Result<String, Problem> {
    data[key]
        .as_str()
        .filter(|s| id(s))
        .map(str::to_owned)
        .ok_or(Problem::Uncertain)
}
