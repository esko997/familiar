//! Native calls describe one intent. All resolution, access checks, review,
//! execution and replies about live state remain with the existing handlers.
mod tools;
use super::{App, Failure, Identity, Result, Scope, actions, images, watch};
use crate::{
    Ask, Turn,
    dispatch::{self, workspace},
    notes, spoken, store,
};
use serde_json::Value;
use tools::{Call, Catalog, Decision, Launch};

fn private_command(text: &str) -> bool {
    dispatch::parse(text).is_some()
        || workspace::parse(text).is_some()
        || notes::parse(text).is_some()
}

fn field(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

impl Launch {
    fn request(self, launch: bool) -> std::result::Result<workspace::Request, &'static str> {
        let harness = if launch {
            Some(match self.agent_type.as_deref().unwrap_or("codex") {
                "claude" => "claude",
                "agy" => "agy",
                "codex" => "codex",
                _ => return Err("Which agent would you like to use?"),
            })
        } else {
            None
        };
        let mut r = workspace::Request {
            host: field(self.host),
            in_space: field(self.space),
            in_tab: field(self.tab),
            space: field(self.new_space),
            tab: field(self.new_tab),
            name: field(self.name),
            harness,
            heard_harness: None,
            task: field(self.task),
        };
        if r.space.is_some() && (r.in_space.is_some() || r.in_tab.is_some())
            || r.tab.is_some() && r.in_tab.is_some()
        {
            return Err("Should I use an existing destination or create a new one?");
        }
        if let (Some(space), Some(tab)) = (&r.in_space, &r.in_tab) {
            r.in_tab = Some(format!("{space} {tab}"));
            r.in_space = None;
        }
        if r.in_space.is_some() && r.tab.is_none() {
            return Err("Which tab in that space should I use?");
        }
        if !launch && r.space.is_none() && r.tab.is_none() {
            return Err("What should I call the new space or tab?");
        }
        Ok(r)
    }
}

async fn result(
    app: &App,
    client: &Identity,
    input: Ask,
    text: String,
    status: bool,
    private: bool,
) -> Result<Turn> {
    store::create(
        &app.db,
        &client.id,
        status,
        input,
        text,
        vec![],
        if private {
            store::Kind::Private
        } else {
            store::Kind::Chat
        },
    )
    .await
}

pub(super) async fn respond(
    app: &App,
    client: &Identity,
    input: Ask,
    mut history: Vec<Value>,
    opening: Option<spoken::Opening>,
) -> Result<Turn> {
    let catalog = Catalog::for_request(app, client, &input.text);
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(app.upstream.config.timeout.min(20)),
        catalog.decide(app, &history, &input.text),
    )
    .await;
    let call = match answer {
        Ok(Ok(Decision::Answer(text))) => {
            let private = private_command(&input.text);
            return result(app, client, input, text, false, private).await;
        }
        Ok(Ok(Decision::Tool(call))) => call,
        // An invalid, interrupted, or unsupported call cannot fall through
        // to an alternative action, an external lookup or another model.
        _ => {
            // A provider outage must not disable a locally answerable
            // status question. No dispatcher or search fallback here.
            if client.can(Scope::Agents) && !private_command(&input.text) {
                let prior = history
                    .iter()
                    .rev()
                    .take_while(|t| t["agent_status"] == true)
                    .filter_map(|t| t["user"].as_str())
                    .collect::<Vec<_>>();
                if let Some(text) = app
                    .sessions()
                    .and_then(|s| crate::agents::named(&s, &input.text, &prior))
                    .or_else(|| app.agents.answer(&input.text, &prior, true))
                {
                    return result(app, client, input, text, true, false).await;
                }
            }
            return result(
                app,
                client,
                input,
                "I couldn't interpret that reliably. I haven't taken any action.".into(),
                false,
                true,
            )
            .await;
        }
    };
    match call {
        Call::AgentStatus { target, filter } => {
            if !client.can(Scope::Agents) {
                return Err(Failure::Forbidden);
            }
            let text = app.agents.filtered(
                app.sessions().as_ref(),
                filter.as_deref().unwrap_or("summary"),
                target.as_deref().unwrap_or("").trim(),
            )?;
            result(app, client, input, text, true, false).await
        }
        Call::WatchAgent { target } => {
            if target.trim().is_empty() || target.len() > 256 {
                return result(
                    app,
                    client,
                    input,
                    "Which agent should I watch?".into(),
                    true,
                    false,
                )
                .await;
            }
            watch::spoken(app, client, input, &target).await
        }
        Call::DraftMessage {
            host,
            name,
            text,
            existing,
        } => {
            if name.trim().is_empty() || text.trim().is_empty() {
                return result(
                    app,
                    client,
                    input,
                    "Who should I message, and what should I tell them?".into(),
                    false,
                    true,
                )
                .await;
            }
            actions::dispatch(
                app,
                client,
                input,
                dispatch::Intent::Message {
                    host: field(host),
                    name,
                    text,
                    existing,
                },
            )
            .await
        }
        Call::DraftNote {
            title,
            content,
            append,
        } => {
            let intent = if append {
                notes::Intent::Append {
                    target: title,
                    content,
                }
            } else {
                notes::Intent::Create { title, content }
            };
            actions::propose(app, client, input, intent).await
        }
        Call::DraftLaunch(spec) => {
            let request = spec.request(true);
            if let Ok(r) = &request
                && r.harness == Some("codex")
                && r.name.is_none()
                && r.space.is_none()
                && r.tab.is_none()
            {
                let intent = dispatch::Intent::Launch {
                    host: r.host.clone(),
                    place: r.in_tab.clone(),
                    profile: None,
                    task: r.task.clone(),
                };
                return actions::dispatch(app, client, input, intent).await;
            }
            actions::workspace(app, client, input, request).await
        }
        Call::DraftWorkspace(spec) => {
            actions::workspace(app, client, input, spec.request(false)).await
        }
        Call::DraftImage { subject } => {
            images::validate(&subject)?;
            actions::image(app, client, input, subject).await
        }
        Call::PublicLookup {} => {
            // Keep web keywords isolated from history even in tool mode.
            history.retain(|t| t["agent_status"] != true);
            super::chat(app, client, input, history, opening).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_destinations_never_become_creations() {
        let existing = Launch {
            space: Some("Garden".into()),
            tab: Some("Sensors".into()),
            agent_type: Some("agy".into()),
            ..Default::default()
        }
        .request(true)
        .unwrap();
        assert_eq!(existing.in_tab.as_deref(), Some("Garden Sensors"));
        assert_eq!(existing.harness, Some("agy"));
        assert!(existing.space.is_none() && existing.tab.is_none());
        assert!(
            Launch {
                space: Some("Existing".into()),
                ..Default::default()
            }
            .request(true)
            .is_err()
        );
        assert!(
            Launch {
                new_space: Some("New".into()),
                tab: Some("Existing".into()),
                ..Default::default()
            }
            .request(true)
            .is_err()
        );
        assert!(Launch::default().request(false).is_err());
    }
}
