//! A transcript subscription lasts for one snapshot. Never route it over the
//! hub or accept a path, session ID or endpoint supplied by the language model.
use super::*;
use crate::observer::Agent;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Direct {
    url: String,
    peer_id: String,
}

#[derive(Default)]
pub struct Replies(HashMap<String, Endpoint>);

pub(super) fn endpoints(
    root: Option<&Path>,
    config_name: &str,
    prefix: &str,
) -> anyhow::Result<HashMap<String, Endpoint>> {
    let mut hosts = HashMap::new();
    if let Some(root) = root
        && root.join(format!("{config_name}.json")).try_exists()?
    {
        let path = root.join(format!("{config_name}.json"));
        ensure!(
            fs::metadata(&path)?.len() <= 65536,
            "invalid reply configuration"
        );
        let config: HashMap<String, Direct> = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid reply configuration"))?;
        ensure!(config.len() <= 64, "too many reply hosts");
        for (host, direct) in config {
            ensure!(protocol::peer_id(&host), "invalid reply host");
            let endpoint = Endpoint::load(
                &direct.url,
                &root.join(format!("{prefix}-{host}.token")),
                &root.join(format!("{prefix}-{host}-ca.pem")),
                &direct.peer_id,
            )?;
            hosts.insert(host, endpoint);
        }
    }
    Ok(hosts)
}
impl Replies {
    pub fn open(root: Option<&Path>) -> anyhow::Result<Self> {
        Ok(Self(endpoints(root, "replies", "reply")?))
    }

    pub async fn read(&self, agent: &Agent) -> Result<String, Problem> {
        let host = &agent.identity.peer;
        let endpoint = self.0.get(host).ok_or(Problem::Unsupported)?;
        let host = &endpoint.host;
        let mut socket = endpoint.connect().await.map_err(|_| Problem::Unavailable)?;
        handshake(&mut socket, host).await?;
        let snapshot = json!({"type":"agent.snapshot"});
        let before = Snapshot::parse(
            host,
            rpc(&mut socket, host, host, snapshot.clone(), false).await?,
        )?;
        let sid = verify(&before, agent)?;
        let data = rpc(
            &mut socket,
            host,
            host,
            json!({"type":"transcript.subscribe","session_id":sid,"limit":4}),
            false,
        )
        .await?;
        if data["host"] != *host || data["session_id"] != sid {
            return Err(Problem::Conflict);
        }
        let text = extract(&data).ok_or(Problem::Missing)?;
        let after = Snapshot::parse(host, rpc(&mut socket, host, host, snapshot, false).await?)?;
        verify(&after, agent)?;
        Ok(text.to_owned())
    }
}

fn verify<'a>(s: &'a Snapshot, a: &Agent) -> Result<&'a str, Problem> {
    let mut boot = a.identity.daemon_id.split('/');
    if boot.next() != Some(&s.daemon_id) || boot.next() != Some(&s.epoch) || a.state != "idle" {
        return Err(Problem::Conflict);
    }
    let session = s
        .sessions
        .iter()
        .find(|v| {
            v.alive
                && !v.needs_input
                && v.state == "idle"
                && v.harness == a.harness
                && v.tab_id == a.tab_id
                && (v.name == a.task || (v.name.is_empty() && a.tab == a.task))
                && v.round_state.as_deref() != Some("active")
                && format!(
                    "{}/{}/{}",
                    v.session_id,
                    v.session_ref,
                    v.round_id.as_deref().unwrap_or("")
                ) == a.identity.session_id
        })
        .ok_or(Problem::Conflict)?;
    Ok(&session.session_id)
}

pub(super) fn extract(data: &Value) -> Option<&str> {
    // Never walk back through a new prompt or a tool to find a stale answer.
    let e = data["entries"]
        .as_array()?
        .iter()
        .rev()
        .find(|e| !(e["role"] == "system" && e["subtype"] == "meta"))?;
    if e["role"] != "assistant"
        || e["status"] != "complete"
        || e["truncated_line"] != false
        || ["tool_args_json", "tool_name", "tool_result"]
            .iter()
            .any(|k| !e[*k].is_null() && e[*k] != "")
    {
        return None;
    }
    let text = e["markdown"].as_str()?;
    if text.trim().is_empty() || text.len() > 32768 || text.contains('\0') {
        return None;
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_final_text() {
        let entry = json!({"role":"assistant","status":"complete","truncated_line":false,"markdown":"exact **reply**"});
        assert_eq!(
            extract(&json!({"entries":[entry]})),
            Some("exact **reply**")
        );
        for last in [
            json!({"role":"user"}),
            json!({"role":"tool"}),
            json!({"role":"thinking"}),
            json!({"role":"system","subtype":"interrupted"}),
        ] {
            assert!(extract(&json!({"entries":[entry,last]})).is_none());
        }
        for (key, val) in [
            ("status", json!("running")),
            ("tool_result", json!("private")),
            ("truncated_line", json!(true)),
        ] {
            let mut bad = entry.clone();
            bad[key] = val;
            assert!(extract(&json!({"entries":[bad]})).is_none());
        }
    }
}
