//! The initial catalog is scoped to this identity. The opt-in harness can
//! compose private reads. Ordinary proposals still go to the review path.
mod context;
mod harness;
pub(super) use harness::{Traces, traces};
mod reply;
mod tools;
use super::{App, Failure, Identity, Result, Scope, actions, images, watch};
use crate::{
    Ask, Turn,
    dispatch::{self, workspace},
    notes, spoken, store,
};
pub(super) use context::Context;
use serde_json::Value;
pub(super) use tools::Call;
use tools::{Catalog, Decision, Launch};

pub(super) async fn work_reference(app: &App, input: &str) -> Option<String> {
    Catalog::reference(app, input).await
}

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

pub(super) async fn status_result(
    app: &App,
    client: &Identity,
    input: Ask,
    answer: crate::agents::Status,
) -> Result<Turn> {
    let turn = result(app, client, input, answer.text, true, false).await?;
    app.actions
        .context
        .focus(&client.id, &turn.conversation_id, answer.focus);
    Ok(turn)
}

pub(super) async fn respond(
    app: &App,
    client: &Identity,
    input: Ask,
    history: Vec<Value>,
    opening: Option<spoken::Opening>,
    cues: Option<super::dialog::CueSender>,
) -> Result<Turn> {
    if let Some(call) = app.actions.context.continuation(&client.id, &input) {
        return update(app, client, input, call).await;
    }
    let mut catalog = Catalog::for_request(app, client, &input.text);
    catalog.style = super::awareness::style(app, client).await?;
    catalog.focused = client.can(Scope::Agents)
        && input
            .conversation_id
            .as_ref()
            .is_some_and(|id| app.actions.context.focus_id(&client.id, id).is_some());
    let answer = if app.tool_harness(client) {
        match harness::run(app, client, &input, &history, &catalog, opening.clone(), cues).await {
            harness::Outcome::Direct(decision) => Ok(Ok(decision)),
            harness::Outcome::Work(response) => {
                return super::awareness::respond(app, client, input, response).await;
            }
        }
    } else {
        tokio::time::timeout(
            std::time::Duration::from_secs(app.upstream.config.timeout.min(20)),
            catalog.decide(app, &history, &input.text),
        )
        .await
    };
    let call = match answer {
        Ok(Ok(Decision::Answer(text))) => {
            if super::awareness::needs_evidence(app, client, &input.text) {
                return result(
                    app,
                    client,
                    input,
                    super::awareness::UNVERIFIED.into(),
                    false,
                    true,
                )
                .await;
            }
            let private = private_command(&input.text)
                || super::awareness::private_topic(app, client, &input.text);
            let user_text = input.text.clone();
            let reply_text = text.clone();
            let turn = result(app, client, input, text, false, private).await?;
            if app.tool_harness(client)
                && let Some(job) =
                    app.working_memory
                        .record(&turn.conversation_id, &user_text, &reply_text)
            {
                super::awareness::spawn_compaction(app, job);
            }
            return Ok(turn);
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
                if let Some(answer) =
                    app.agents
                        .local_status(app.sessions().as_ref(), &input.text, &prior, true)
                {
                    return status_result(app, client, input, answer).await;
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
    let call = if matches!(call, Call::FindAgents {}) {
        let Some(s) = app.sessions() else {
            return result(
                app,
                client,
                input,
                "I can't get fresh agent labels right now.".into(),
                false,
                true,
            )
            .await;
        };
        let labels:Vec<_>=s.agents.iter().take(64).map(|a|serde_json::json!({"name":a.task,"host":a.host,"project":a.project,"tab":a.tab,"state":a.state})).collect();
        let catalog =
            Catalog::for_request(app, client, &input.text).after_lookup(Value::Array(labels));
        match tokio::time::timeout(
            std::time::Duration::from_secs(12),
            catalog.decide(app, &[], &input.text),
        )
        .await
        {
            Ok(Ok(Decision::Tool(next))) => next,
            _ => {
                return result(
                    app,
                    client,
                    input,
                    "Which Side2 agent or project do you mean?".into(),
                    false,
                    true,
                )
                .await;
            }
        }
    } else {
        call
    };
    apply(app, client, input, history, opening, call).await
}

pub(super) async fn revise(app: &App, client: &Identity, input: Ask) -> Result<Turn> {
    let call = app.actions.edit(&client.id, &input)?;
    update(app, client, input, call).await
}

async fn update(app: &App, client: &Identity, input: Ask, old: Call) -> Result<Turn> {
    let catalog = Catalog::for_request(app, client, &input.text).edit(&old)?;
    match tokio::time::timeout(
        std::time::Duration::from_secs(15),
        catalog.decide(app, &[], &input.text),
    )
    .await
    {
        Ok(Ok(Decision::Tool(call))) => apply(app, client, input, vec![], None, call).await,
        _ => {
            result(
                app,
                client,
                input,
                "I dropped the draft. Nothing was sent.".into(),
                false,
                true,
            )
            .await
        }
    }
}

async fn apply(
    app: &App,
    client: &Identity,
    input: Ask,
    history: Vec<Value>,
    opening: Option<spoken::Opening>,
    call: Call,
) -> Result<Turn> {
    let original = call.clone();
    let mut turn = execute(app, client, input, history, opening, call).await?;
    if turn.action_id.is_some() {
        app.actions.remember(&client.id, &mut turn, original);
    } else if matches!(original, Call::DraftLaunch(_) | Call::DraftWorkspace(_))
        && turn.text.ends_with('?')
    {
        app.actions
            .context
            .wait(&client.id, &turn.conversation_id, original);
    }
    Ok(turn)
}

async fn execute(
    app: &App,
    client: &Identity,
    input: Ask,
    mut history: Vec<Value>,
    opening: Option<spoken::Opening>,
    call: Call,
) -> Result<Turn> {
    match call {
        Call::WorkDigest { view, target } => {
            super::awareness::read_only(app, client, input, &view, target).await
        }
        Call::PendingQuestions { next } => {
            super::questions::handle(app, client, input, super::questions::Intent::Read(next)).await
        }
        Call::DraftAnswer { option } => {
            super::questions::handle(app, client, input, super::questions::Intent::Pick(option))
                .await
        }
        Call::HandbookSearch { query } => super::handbook::handle(app, client, input, query).await,
        Call::RecallMemory { query } => {
            super::library::handle(app, client, input, false, query).await
        }
        Call::DraftMemory { text } => super::library::handle(app, client, input, true, text).await,
        Call::AgentReply { target, verbatim } => {
            reply::read(app, client, input, target, verbatim).await
        }
        Call::FindAgents {} => Err(Failure::BadInput),
        Call::WatchAgents { target } => watch::propose(app, client, input, &target, true).await,
        Call::AgentStatus { target, filter } => {
            if !client.can(Scope::Agents) {
                return Err(Failure::Forbidden);
            }
            let sessions = app.sessions();
            let target = target.as_deref().unwrap_or("").trim();
            let answer = if !target.is_empty() && context::reference(target) {
                match sessions
                    .as_ref()
                    .and_then(|s| app.actions.context.resolve(client, &input, s, target))
                {
                    Some(agent) => crate::agents::Status::session(&agent),
                    None => crate::agents::Status {
                        text: "Which Side2 agent do you mean?".into(),
                        focus: None,
                    },
                }
            } else {
                app.agents.filtered(
                    sessions.as_ref(),
                    filter.as_deref().unwrap_or("summary"),
                    target,
                )?
            };
            status_result(app, client, input, answer).await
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
            let target = if context::reference(&target) {
                app.sessions()
                    .and_then(|s| app.actions.context.resolve(client, &input, &s, &target))
                    .map(|a| format!("{} {}", a.task, a.host))
                    .unwrap_or(target)
            } else {
                target
            };
            watch::spoken(app, client, input, &target).await
        }
        Call::DraftMessage {
            host,
            name,
            text,
            existing,
        } => {
            let (host, name) = if context::reference(&name) {
                let Some(agent) = app
                    .sessions()
                    .and_then(|s| app.actions.context.resolve(client, &input, &s, &name))
                else {
                    return result(
                        app,
                        client,
                        input,
                        "Which agent should receive that message?".into(),
                        false,
                        true,
                    )
                    .await;
                };
                (Some(agent.host), agent.task)
            } else {
                (host, name)
            };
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
            if spec.host.is_none()
                && spec.tab.is_none()
                && spec.new_tab.is_none()
                && spec.new_space.is_none()
                && spec.space.is_none()
            {
                return result(
                    app,
                    client,
                    input,
                    "Which host or tab should I use?".into(),
                    false,
                    true,
                )
                .await;
            }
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
