//! Direct, pinned Side2 sessions. Never look up a destination by display name.
//! A submit receipt is NOT a reply. Only a new matching user/assistant pair
//! bracketed by consistent idle observations may be read aloud.
use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    session_id: String,
    session_ref: String,
    tab_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    url: String,
    host: String,
    epoch: String,
    space_id: String,
    sessions: BTreeMap<String, Target>,
}

pub struct Assistants {
    api: Client,
    config: Config,
}

impl Assistants {
    pub fn open(root: Option<&Path>) -> anyhow::Result<Option<Self>> {
        let Some(root) = root else { return Ok(None) };
        let path = root.join("assistants.json");
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            fs::metadata(&path)?.len() <= 16384,
            "invalid assistants configuration"
        );
        let config: Config = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid assistants configuration"))?;
        let mut ids = std::collections::HashSet::new();
        ensure!(
            id(&config.epoch)
                && id(&config.space_id)
                && !config.sessions.is_empty()
                && config.sessions.iter().all(|(key, t)| matches!(
                    key.as_str(),
                    "codex" | "claude" | "agy"
                ) && id(&t.session_id)
                    && id(&t.tab_id)
                    && opaque(&t.session_ref)
                    && ids.insert(&t.session_id)),
            "invalid assistant session pins"
        );
        let endpoint = Endpoint::load(
            &config.url,
            &root.join("assistants.token"),
            &root.join("assistants-ca.pem"),
            &config.host,
        )?;
        let routes = Routes::new(super::Config {
            url: config.url.clone(),
            host: config.host.clone(),
            peers: HashMap::new(),
            discover_peers: false,
            defaults: HashMap::new(),
        })?;
        Ok(Some(Self {
            api: Client {
                endpoint,
                routes,
                read_only: false,
                discover_peers: false,
            },
            config,
        }))
    }
    pub fn names(&self) -> Vec<&str> {
        self.config.sessions.keys().map(String::as_str).collect()
    }

    pub async fn available(&self, name: &str) -> bool {
        self.session(name)
            .await
            .is_ok_and(|s| s.can_message && ready(&s))
    }
    async fn session(&self, name: &str) -> Result<Session, Problem> {
        let target = self.config.sessions.get(name).ok_or(Problem::Denied)?;
        let snap = self.api.snapshot(&self.config.host).await?;
        if snap.epoch != self.config.epoch {
            return Err(Problem::Conflict);
        }
        snap.sessions
            .into_iter()
            .find(|s| {
                s.alive
                    && s.session_id == target.session_id
                    && s.session_ref == target.session_ref
                    && s.space_id == self.config.space_id
                    && s.tab_id == target.tab_id
                    && s.harness == name
            })
            .ok_or(Problem::Conflict)
    }

    async fn tail(&self, session: &Session) -> Result<Value, Problem> {
        let host = self.api.host();
        let mut socket = self
            .api
            .endpoint
            .connect()
            .await
            .map_err(|_| Problem::Unavailable)?;
        let data = exchange(
            &mut socket,
            host,
            host,
            json!({"type":"transcript.subscribe",
            "session_id":session.session_id,"limit":12}),
            false,
        )
        .await?;
        if data["host"] != host || data["session_id"] != session.session_id {
            return Err(Problem::Conflict);
        }
        Ok(data)
    }

    pub async fn ask(&self, name: &str, question: &str, key: &str) -> Result<String, Problem> {
        let before = self.session(name).await?;
        if !before.can_message || !ready(&before) || !valid_text(question) {
            return Err(Problem::Denied);
        }
        // Side2 assigns a new uid for each user entry. Even a repeated
        // question must have a new entry. Fail closed if the feed is lost.
        let tail = self.tail(&before).await?;
        let entries = tail["entries"].as_array().ok_or(Problem::Invalid)?;
        let prior: Vec<_> = entries
            .iter()
            .filter_map(|e| e.get("uid"))
            .cloned()
            .collect();
        let receipt = self
            .api
            .message(
                &self.config.host,
                &self.config.epoch,
                &before.session_id,
                &before.session_ref,
                question,
                key,
            )
            .await?;
        if receipt.status != "submitted" {
            return Err(Problem::Uncertain);
        }
        loop {
            tokio::time::sleep(Duration::from_millis(450)).await;
            let now = self.session(name).await.map_err(|_| Problem::Uncertain)?;
            if now.needs_input || matches!(now.state.as_str(), "blocked" | "exited") {
                return Err(Problem::Conflict);
            }
            if !ready(&now) {
                continue;
            }
            let reply = self.tail(&now).await.map_err(|_| Problem::Uncertain)?;
            let Some(answer) = paired(&reply, &prior, question) else {
                continue;
            };
            let after = self.session(name).await.map_err(|_| Problem::Uncertain)?;
            if !ready(&after) || after.round_id != now.round_id {
                return Err(Problem::Conflict);
            }
            return Ok(answer.to_owned());
        }
    }
}

fn ready(s: &Session) -> bool {
    s.state == "idle" && !s.needs_input && s.round_state.as_deref() != Some("active")
}

fn paired<'a>(tail: &'a Value, prior: &[Value], question: &str) -> Option<&'a str> {
    let answer = replies::extract(tail)?;
    let mut recent = tail["entries"]
        .as_array()?
        .iter()
        .rev()
        .filter(|e| !(e["role"] == "system" && e["subtype"] == "meta"));
    let last = recent.next()?;
    // Side2 may report one or more separate reasoning entries. Ignore
    // their content entirely. A tool event or another answer is a boundary.
    let user = recent.find(|e| {
        e["role"] != "thinking"
            || e["status"] != "complete"
            || ["tool_args_json", "tool_name", "tool_result"]
                .iter()
                .any(|k| !e[*k].is_null() && e[*k] != "")
    })?;
    for entry in [last, user] {
        let uid = entry.get("uid")?;
        if uid.is_null() || prior.contains(uid) {
            return None;
        }
    }
    (user["role"] == "user"
        && user["truncated_line"] == false
        && user["markdown"].as_str()?.trim() == question.trim())
    .then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_reasoning_cannot_be_returned_or_bridge_a_tool() {
        let mut data = json!({"entries":[
            {"role":"user","markdown":"Question?","uid":"a","truncated_line":false},
            {"role":"thinking","markdown":"hidden","status":"complete","uid":"c"},
            {"role":"thinking","status":"complete","uid":"d"},
            {"role":"assistant","markdown":"Yes.","status":"complete","uid":"b","truncated_line":false}]});
        assert_eq!(paired(&data, &[], "Question?"), Some("Yes."));
        assert_eq!(paired(&data, &[json!("a")], "Question?"), None);
        assert_eq!(paired(&data, &[], "Different?"), None);
        data["entries"][1]["tool_name"] = json!("read");
        assert_eq!(paired(&data, &[], "Question?"), None);
        data["entries"][1]["role"] = json!("tool");
        assert_eq!(paired(&data, &[], "Question?"), None);
        data["entries"].as_array_mut().unwrap().pop();
        assert_eq!(paired(&data, &[], "Question?"), None);
    }
    #[test]
    fn only_new_correlated_answers() {
        let mut data = json!({"entries":[
            {"role":"user","markdown":"Question?","uid":"a","truncated_line":false},
            {"role":"assistant","markdown":"Yes.","status":"complete","uid":"b","truncated_line":false}]});
        assert_eq!(paired(&data, &[], "Question?"), Some("Yes."));
        assert_eq!(paired(&data, &[json!("a")], "Question?"), None);
        assert_eq!(paired(&data, &[json!("b")], "Question?"), None);
        assert_eq!(paired(&data, &[], "Different?"), None);
        data["entries"][1]["status"] = json!("streaming");
        assert_eq!(paired(&data, &[], "Question?"), None);
        data["entries"][1]["status"] = json!("complete");
        data["entries"][1]["tool_name"] = json!("shell");
        assert_eq!(paired(&data, &[], "Question?"), None);
    }
}
