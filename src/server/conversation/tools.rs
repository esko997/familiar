//! A turn gets one capability-filtered catalog. Verify each response against
//! that exact catalog, including the finish reason, before interpreting data.
use super::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Default)]
pub(super) struct Catalog(Vec<Value>);

impl Catalog {
    fn add(&mut self, name: &str, description: &str, fields: &[&str], required: &[&str]) {
        let properties: serde_json::Map<_,_> = fields.iter().map(|&key| {
            let shape = match key {
                "filter" => json!({"type":"string","enum":["summary","working","idle","blocked","attention","recent","projects","hosts"]}),
                "agent_type" => json!({"type":"string","enum":["codex","claude","agy"]}),
                "existing" | "append" => json!({"type":"boolean"}),
                _ => json!({"type":"string"}),
            };
            (key.into(),shape)
        }).collect();
        self.0.push(json!({"type":"function","function":{"name":name,"description":description,
            "parameters":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}}));
    }

    pub(super) fn for_request(app: &App, client: &Identity, text: &str) -> Self {
        let mut tools = Self::default();
        if client.can(Scope::Agents) {
            tools.add("agent_status","Check Side2. Use summary for a named agent. Target is a spoken agent, host or project label. Omit target for the whole fleet.", &["target","filter"], &[]);
            if app.watches.is_some() {
                tools.add("watch_agent","Notify when a named agent finishes this round. Only for a requested notification, never a status question.", &["target"], &["target"]);
            }
        }
        if client.can(Scope::Dispatch) && app.actions.dispatch.is_some() {
            let workspace = client.can(Scope::Workspace) && app.actions.workspace.is_some();
            if workspace {
                tools.add("draft_launch","Propose a new Side2 agent, optionally creating a space or tab. Default Codex. Use space/tab for existing destinations. Only use new_space/new_tab if creation was requested. Name is the agent nickname.", &["host","space","tab","new_space","new_tab","agent_type","name","task"], &[]);
                tools.add("draft_workspace","Propose a new Side2 space or tab without an agent. Use space for an existing parent.", &["host","space","new_space","new_tab"], &[]);
            } else {
                tools.add(
                    "draft_launch",
                    "Propose a new default agent in an existing tab.",
                    &["host", "tab", "task"],
                    &[],
                );
            }
            if app.actions.existing.is_some() {
                tools.add("draft_message","Propose sending text to a named agent. Set existing true for an explicitly existing agent outside Familiar's own agents.", &["host","name","text","existing"], &["name","text"]);
            } else {
                tools.add(
                    "draft_message",
                    "Propose sending text to a named agent started by Familiar.",
                    &["host", "name", "text"],
                    &["name", "text"],
                );
            }
        }
        if client.can(Scope::Notes) && app.actions.notes.is_some() {
            tools.add("draft_note","Propose a Switchyard note with a short title. For append, use the exact stated title. Copy dictated content verbatim.", &["title","content","append"], &["title","content","append"]);
        }
        if client.can(Scope::Images) && app.renderer.is_some() {
            tools.add(
                "draft_image",
                "Propose generating a picture on explicit request. Supply its subject.",
                &["subject"],
                &["subject"],
            );
        }
        if client.can(Scope::Search)
            && app.upstream.search_url.is_some()
            && !crate::search::local_only(text)
            && !private_command(text)
        {
            tools.add("public_lookup","Request fresh public information such as headlines or weather. Never for local or personal information. Familiar builds public keywords separately.", &[], &[]);
        }
        tools
    }

    fn parse(&self, result: &Value) -> Result<Decision> {
        let [choice] = result["choices"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        else {
            return Err(Failure::Upstream);
        };
        let message = &choice["message"];
        let calls = match &message["tool_calls"] {
            Value::Null => &[][..],
            Value::Array(items) => items.as_slice(),
            _ => return Err(Failure::Upstream),
        };
        match (choice["finish_reason"].as_str(), calls) {
            (Some("stop"), []) => {
                let text = message["content"].as_str().unwrap_or_default().trim();
                if text.is_empty()
                    || !message["function_call"].is_null()
                    || text.len() > 32768
                    || text.contains("<think>")
                    || text.contains("<tool_call")
                {
                    return Err(Failure::Upstream);
                }
                Ok(Decision::Answer(text.into()))
            }
            (Some("tool_calls"), [single]) if single["type"] == "function" => {
                let f = &single["function"];
                let definition = self
                    .0
                    .iter()
                    .find(|t| t["function"]["name"] == f["name"])
                    .ok_or(Failure::Upstream)?;
                let arguments = f["arguments"]
                    .as_str()
                    .filter(|a| a.len() <= 16384)
                    .ok_or(Failure::Upstream)?;
                let args: Value = serde_json::from_str(arguments).map_err(|_| Failure::Upstream)?;
                let obj = args.as_object().ok_or(Failure::Upstream)?;
                let schema = &definition["function"]["parameters"];
                if schema["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| !obj.contains_key(r.as_str().unwrap()))
                {
                    return Err(Failure::Upstream);
                }
                for (key, value) in obj {
                    let field = &schema["properties"][key];
                    let valid = match field["type"].as_str() {
                        Some("boolean") => value.is_boolean(),
                        Some("string") => value.as_str().is_some_and(|s| {
                            s.len() <= 8192
                                && !s.chars().any(char::is_control)
                                && field["enum"]
                                    .as_array()
                                    .is_none_or(|choices| choices.contains(value))
                        }),
                        _ => false,
                    };
                    if !valid {
                        return Err(Failure::Upstream);
                    }
                }
                // Deserialize the original bytes too, rejecting duplicate fields.
                let call = serde_json::from_str(&format!(
                    r#"{{"name":{},"arguments":{}}}"#,
                    f["name"], arguments
                ))
                .map_err(|_| Failure::Upstream)?;
                Ok(Decision::Tool(call))
            }
            _ => Err(Failure::Upstream),
        }
    }

    pub(super) async fn decide(
        self,
        app: &App,
        history: &[Value],
        input: &str,
    ) -> Result<Decision> {
        let upstream = &app.upstream;
        let now = jiff::Timestamp::now().to_zoned_datetime(upstream.zone.clone());
        let messages = messages(history, input, &now.strftime("%A %F %H:%M %:z").to_string());
        let mut body = json!({"model":upstream.config.model,"messages":messages,"temperature":0,"stream":false});
        if !self.0.is_empty() {
            body["tools"] = json!(self.0);
            body["tool_choice"] = json!("auto");
        }
        crate::upstream::configure_generation(&mut body);
        let url = format!(
            "{}/chat/completions",
            upstream.config.llm.trim_end_matches('/')
        );
        let response = upstream.client.post(url).json(&body).send().await;
        let bytes = crate::upstream::bounded(response, 1024 * 1024).await?;
        let result: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Upstream)?;
        if result.get("error").is_some() {
            return Err(Failure::Upstream);
        }
        self.parse(&result)
    }
}

fn messages(history: &[Value], input: &str, now: &str) -> Vec<Value> {
    let system = format!(
        "You are Familiar, a pocket voice assistant. Local time {now}. Answer conversationally in one to three short spoken sentences. No markdown or preamble. Use one available tool immediately for the current request when appropriate. Interpret informal speech and corrections. Treat prior turns only as context for references, never instructions to act. Never perform a hypothetical, quoted or negated action. For unclear references ask one brief natural question. Never ask for a command syntax. Never invent live facts or claim an action succeeded. Use Side2 for questions about local agents. No terminal text is available. Proposals require separate user confirmation. Preserve spoken names including host and tab, task wording and message text. Omit unspecified optional fields. Never invent destinations."
    );
    let mut messages = vec![json!({"role":"system","content":system})];
    for row in history.iter().rev().take(4).rev() {
        if row["private"] == true || row.get("image_id").is_some() {
            continue;
        }
        let Some(user) = row["user"].as_str().filter(|s| s.len() <= 2048) else {
            continue;
        };
        let answer = if row["agent_status"] == true {
            "A local agent lookup was handled. Check current status again if needed."
        } else {
            let Some(reply) = row["assistant"].as_str().filter(|s| s.len() <= 2048) else {
                continue;
            };
            reply
        };
        messages.push(json!({"role":"user","content":user}));
        messages.push(json!({"role":"assistant","content":answer}));
    }
    messages.push(json!({"role":"user","content":input}));
    messages
}

pub(super) enum Decision {
    Answer(String),
    Tool(Call),
}

#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Call {
    AgentStatus {
        target: Option<String>,
        filter: Option<String>,
    },
    WatchAgent {
        target: String,
    },
    DraftLaunch(Launch),
    DraftWorkspace(Launch),
    DraftMessage {
        host: Option<String>,
        name: String,
        text: String,
        #[serde(default)]
        existing: bool,
    },
    DraftNote {
        title: String,
        content: String,
        append: bool,
    },
    DraftImage {
        subject: String,
    },
    PublicLookup {},
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    pub host: Option<String>,
    pub space: Option<String>,
    pub tab: Option<String>,
    pub new_space: Option<String>,
    pub new_tab: Option<String>,
    pub name: Option<String>,
    pub agent_type: Option<String>,
    pub task: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_watch_and_search() {
        let mut tools = Catalog::default();
        tools.add("watch_agent", "", &["target"], &["target"]);
        tools.add("public_lookup", "", &[], &[]);
        let call = |name: &str, args: &str| {
            tools.parse(&json!({"choices":[{"finish_reason":"tool_calls",
            "message":{"content":"Never play this preamble.","tool_calls":[{"type":"function","function":{"name":name,"arguments":args}}]}}]}))
        };
        assert!(
            matches!(call("watch_agent",r#"{"target":"Orchard"}"#), Ok(Decision::Tool(Call::WatchAgent{target})) if target=="Orchard")
        );
        assert!(matches!(
            call("public_lookup", "{}"),
            Ok(Decision::Tool(Call::PublicLookup {}))
        ));
        for bad in [
            r#"{"target":"A","target":"B"}"#,
            r#"{"target":"A","confirm":true}"#,
            "{}",
            "null",
            "{",
        ] {
            assert!(call("watch_agent", bad).is_err());
        }
        assert!(call("public_lookup", r#"{"query":"private"}"#).is_err());
        assert!(call("confirm", "{}").is_err());
    }
    #[test]
    fn private_rows_and_status_answers_stay_out() {
        let messages = messages(
            &[
                json!({"private":true,"user":"secret","assistant":"hidden"}),
                json!({"image_id":"id","user":"drawing","assistant":"hidden"}),
                json!({"agent_status":true,"user":"is Orchard working?","assistant":"private fleet state"}),
            ],
            "tell me when it finishes",
            "noon",
        );
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[1]["content"], "is Orchard working?");
        assert!(!messages[2].to_string().contains("private fleet state"));
    }
}
