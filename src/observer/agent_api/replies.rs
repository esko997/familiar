//! A transcript subscription lasts for one snapshot. Normal reply reads stay
//! direct. Only the dedicated fleet reader may route a progress snapshot.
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
        let data = self.transcript(agent, false).await?;
        extract(&data).map(str::to_owned).ok_or(Problem::Missing)
    }

    /// A bounded, direct read for a background progress report. Only complete
    /// assistant text can leave this adapter. A new user turn is a hard boundary.
    pub async fn report(&self, agent: &Agent) -> Result<Option<String>, Problem> {
        let data = self.transcript(agent, true).await?;
        report(&data, agent.state != "idle")
    }

    pub fn covers(&self, host: &str) -> bool {
        self.0.contains_key(host)
    }

    async fn transcript(&self, agent: &Agent, progress: bool) -> Result<Value, Problem> {
        let host = &agent.identity.peer;
        let endpoint = self.0.get(host).ok_or(Problem::Unsupported)?;
        read_session(endpoint, &endpoint.host, agent, progress).await
    }
}

pub(super) async fn read_session(
    endpoint: &Endpoint,
    host: &str,
    agent: &Agent,
    progress: bool,
) -> Result<Value, Problem> {
    let hub = &endpoint.host;
    let mut socket = endpoint.connect().await.map_err(|_| Problem::Unavailable)?;
    handshake(&mut socket, hub).await?;
    let snapshot = json!({"type":"agent.snapshot"});
    let before = Snapshot::parse(
        host,
        rpc(&mut socket, hub, host, snapshot.clone(), false).await?,
    )?;
    let sid = verify(&before, agent, progress)?;
    let data = rpc(
        &mut socket,
        hub,
        host,
        json!({"type":"transcript.subscribe","session_id":sid,"limit":if progress {24} else {4}}),
        false,
    )
    .await?;
    if data["host"] != host || data["session_id"] != sid {
        return Err(Problem::Conflict);
    }
    let after = Snapshot::parse(host, rpc(&mut socket, hub, host, snapshot, false).await?)?;
    verify(&after, agent, progress)?;
    Ok(data)
}

fn verify<'a>(s: &'a Snapshot, a: &Agent, progress: bool) -> Result<&'a str, Problem> {
    let mut boot = a.identity.daemon_id.split('/');
    if boot.next() != Some(&s.daemon_id)
        || boot.next() != Some(&s.epoch)
        || (!progress && a.state != "idle")
    {
        return Err(Problem::Conflict);
    }
    let session = s
        .sessions
        .iter()
        .find(|v| {
            v.alive
                && (if v.needs_input { "blocked" } else { &v.state }) == a.state
                && v.harness == a.harness
                && v.tab_id == a.tab_id
                && (v.name == a.task || (v.name.is_empty() && a.tab == a.task))
                && (progress || v.round_state.as_deref() != Some("active"))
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

// Suppress the whole visible turn before assembling or fingerprinting a
// report. A request to keep something out of memory may precede the actual
// detail by several sentences. Never send the requesting user's words on.
fn withheld(entry: &Value) -> bool {
    if !matches!(entry["role"].as_str(), Some("user" | "assistant")) {
        return false;
    }
    let Some(raw) = entry["markdown"].as_str() else {
        return false;
    };
    let words = raw
        .to_lowercase()
        .replace('’', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    [
        "off the record",
        "off-the-record",
        "keep this private",
        "do not store",
        "don't store",
        "do not remember",
        "don't remember",
        "do not save",
        "don't save",
        "do not log",
        "don't log",
        "do not retain",
        "don't retain",
        "leave this out of memory",
    ]
    .iter()
    .any(|s| words.contains(s))
}

pub(super) fn report(data: &Value, active: bool) -> Result<Option<String>, Problem> {
    let entries = data["entries"]
        .as_array()
        .filter(|v| v.len() <= 24)
        .ok_or(Problem::Invalid)?;
    if data["resync_required"] == true {
        return Err(Problem::Conflict);
    }
    let start = entries.iter().rposition(|v| v["role"] == "user");
    // Without a visible boundary we cannot place a busy agent's old answer
    // in the current round. Fall back to status until there is evidence.
    if active && start.is_none() {
        return Ok(None);
    }
    if entries[start.unwrap_or(0)..].iter().any(withheld) {
        return Ok(None);
    }
    let mut batch = vec![];
    let mut bytes = 0;
    for e in entries[start.map_or(0, |n| n + 1)..].iter().rev() {
        // A notification about an earlier task is not a current report.
        if e["role"] == "system" && e["subtype"] == "interrupted" {
            break;
        }
        if e["role"] != "assistant" {
            continue;
        }
        let Some(s) = complete(e) else { break };
        bytes += s.len() + 1;
        if bytes > 32769 {
            break;
        }
        batch.push(s);
        if batch.len() == 4 || start.is_none() {
            break;
        }
    }
    batch.reverse();
    Ok((!batch.is_empty()).then(|| batch.join("\n")))
}

pub(super) fn extract(data: &Value) -> Option<&str> {
    // Never walk back through a new prompt or a tool to find a stale answer.
    let e = data["entries"]
        .as_array()?
        .iter()
        .rev()
        .find(|e| !(e["role"] == "system" && e["subtype"] == "meta"))?;
    complete(e)
}

fn complete(e: &Value) -> Option<&str> {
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
    fn no_retention_request_applies_to_the_whole_visible_turn() {
        let answer = json!({"role":"assistant","status":"complete","truncated_line":false,
            "markdown":"We decided to use a blue light."});
        for (role, body) in [
            ("user", "Please don’t save this. We need a new signal."),
            ("assistant", "Off the record. This is a separate sentence."),
            ("user", "DO NOT\nRETAIN this exchange."),
        ] {
            let marker =
                json!({"role":role,"markdown":body,"status":"complete","truncated_line":false});
            let data = json!({"entries":[marker,answer]});
            assert!(report(&data, false).unwrap().is_none());
            let later =
                json!({"entries":[marker,answer,{"role":"user","markdown":"New task"},answer]});
            assert_eq!(
                report(&later, true).unwrap().as_deref(),
                answer["markdown"].as_str()
            );
        }
    }

    #[test]
    fn current_round_stops_at_user_boundary_and_drops_tool_fields() {
        let text = |s: &str| json!({"role":"assistant","markdown":s,"status":"complete","truncated_line":false});
        let old = text("old report");
        let user = json!({"role":"user","markdown":"private request"});
        let tool = json!({"role":"tool","tool_result":"never read"});
        let current = text("new report");
        let fixture = json!({"entries":[old,user,text("choice"),tool,current]});
        assert_eq!(
            report(&fixture, true).unwrap().as_deref(),
            Some("choice\nnew report")
        );
        assert!(
            report(&json!({"entries":[old,tool]}), true)
                .unwrap()
                .is_none()
        );
        assert!(
            report(&json!({"entries":[old,user]}), false)
                .unwrap()
                .is_none()
        );
        assert!(
            report(
                &json!({"entries":[user,current,{"role":"assistant","status":"running"}]}),
                true
            )
            .unwrap()
            .is_none()
        );
    }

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
