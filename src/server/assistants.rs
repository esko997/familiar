//! An explicit destination is resolved locally before history or tool planning.
//! Route only this utterance. Provider context belongs to the Side2 session.
use super::*;
use crate::observer::agent_api::{Assistants, Problem};
use std::time::Duration;
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Route {
    Local,
    Enter(&'static str),
    Ask(&'static str, String),
}
pub(super) fn label(name: &str) -> &'static str {
    match name {
        "codex" => "Codex",
        "claude" => "Claude",
        "agy" => "Antigravity",
        _ => "Familiar",
    }
}

fn take<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    let rest = &text[head.len()..];
    if !head.eq_ignore_ascii_case(prefix)
        || rest.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(rest.trim_start_matches(|c: char| c.is_whitespace() || ",:?!.".contains(c)))
}

fn explicit(text: &str) -> Option<Route> {
    let mut text = text.trim();
    for prefix in ["hey familiar", "familiar", "could you", "can you", "please"] {
        text = take(text, prefix).unwrap_or(text);
    }
    if [
        "back to familiar",
        "go back to familiar",
        "switch back to familiar",
        "switch to familiar",
        "back to muse",
        "switch back to muse",
        "switch back",
        "go back to muse",
        "stop talking to the assistant",
        "back to local",
    ]
    .iter()
    .any(|s| {
        take(text, s).is_some_and(|tail| {
            matches!(
                tail.to_ascii_lowercase().trim_end_matches(['.', '!', '?']),
                "" | "please"
            )
        })
    }) {
        return Some(Route::Local);
    }
    let (target, stay) = if let Some(t) = take(text, "ask") {
        (t, false)
    } else {
        (
            [
                "talk to",
                "speak to",
                "switch to",
                "let me talk to",
                "let's talk to",
            ]
            .iter()
            .find_map(|p| take(text, p))?,
            true,
        )
    };
    // No fuzzy matching across a network disclosure boundary.
    for (name, alias) in [
        ("claude", "claude"),
        ("codex", "codex"),
        ("agy", "antigravity"),
        ("agy", "anti gravity"),
        ("agy", "anti-gravity"),
        ("agy", "agy"),
    ] {
        if let Some(body) = take(target, alias) {
            return if stay {
                matches!(
                    body.to_ascii_lowercase().trim_end_matches(['.', '!', '?']),
                    "" | "please" | "for a bit" | "for a while" | "for now"
                )
                .then_some(Route::Enter(name))
            } else {
                Some(Route::Ask(name, body.to_owned()))
            };
        }
    }
    None
}

pub(super) async fn active(
    app: &App,
    client: &Identity,
    thread: &str,
) -> Result<Option<&'static str>> {
    if !client.can(Scope::Assistants) {
        return Ok(None);
    }
    let name: Option<String> =
        sqlx::query_scalar("SELECT assistant FROM assistant_routes WHERE owner=? AND thread=?")
            .bind(&client.id)
            .bind(thread)
            .fetch_optional(&app.db)
            .await?;
    Ok(match name.as_deref() {
        Some("claude") => Some("claude"),
        Some("codex") => Some("codex"),
        Some("agy") => Some("agy"),
        _ => None,
    })
}
pub(super) async fn route(app: &App, client: &Identity, input: &Ask) -> Result<Option<Route>> {
    if let Some(r) = explicit(&input.text) {
        return Ok(Some(r));
    }
    let Some(id) = input.conversation_id.as_deref() else {
        return Ok(None);
    };
    let Some(name) = active(app, client, id).await? else {
        return Ok(None);
    };
    Ok(Some(Route::Ask(name, input.text.trim().into())))
}

pub(super) async fn respond(
    app: &App,
    client: &Identity,
    api: &Assistants,
    input: Ask,
    route: Route,
) -> Result<Turn> {
    if !client.can(Scope::Assistants) || client.group() != "owner" {
        return Err(Failure::Forbidden);
    }
    // Commit the private retry marker BEFORE the first Side2 write. If the
    // device disconnects, its retry can never send a second paid request.
    let mut turn = store::create(
        &app.db,
        &client.id,
        false,
        input,
        String::new(),
        vec![],
        store::Kind::Private,
    )
    .await?;

    turn.text = match route {
        Route::Local => {
            sqlx::query("DELETE FROM assistant_routes WHERE owner=? AND thread=?")
                .bind(&client.id)
                .bind(&turn.conversation_id)
                .execute(&app.db)
                .await?;
            "You're back with Familiar.".into()
        }
        Route::Enter(name) => {
            if api.available(name).await {
                sqlx::query("INSERT INTO assistant_routes(owner,thread,assistant) VALUES(?,?,?) ON CONFLICT(owner,thread) DO UPDATE SET assistant=excluded.assistant")
                    .bind(&client.id).bind(&turn.conversation_id).bind(name).execute(&app.db).await?;
                format!("Talking to {}. Say back to Familiar to stop.", label(name))
            } else {
                sqlx::query("DELETE FROM assistant_routes WHERE owner=? AND thread=?")
                    .bind(&client.id)
                    .bind(&turn.conversation_id)
                    .execute(&app.db)
                    .await?;
                format!("{} isn't ready. You're with Familiar.", label(name))
            }
        }
        Route::Ask(name, question) => {
            let who = label(name);
            if !api.names().contains(&name) {
                format!("{who} isn't set up. Nothing was sent.")
            } else if !crate::observer::agent_api::valid_text(&question) {
                format!("What would you like to ask {who}? Use one short question.")
            } else {
                match tokio::time::timeout(
                    Duration::from_secs(40),
                    api.ask(name, &question, &turn.turn_id),
                )
                .await
                {
                    Ok(Ok(text)) => {
                        turn.verbatim = true;
                        format!("{who}. {text}")
                    }
                    Ok(Err(Problem::Denied)) => {
                        format!("{who} isn't ready for a question. Nothing was sent.")
                    }
                    Ok(Err(Problem::Conflict)) => {
                        format!("The {who} session changed or needs attention. Please check Side2.")
                    }
                    Ok(Err(Problem::Uncertain)) | Err(_) => format!(
                        "I couldn't verify a new answer from {who}. Check Side2 before asking again."
                    ),
                    _ => format!("I couldn't reach {who}. Please check Side2."),
                }
            }
        }
    };
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_only() {
        assert_eq!(
            explicit("Could you please ask Claude, Explain C++?"),
            Some(Route::Ask("claude", "Explain C++?".into()))
        );
        assert_eq!(
            explicit("Ask Anti Gravity: What's new?"),
            Some(Route::Ask("agy", "What's new?".into()))
        );
        assert_eq!(
            explicit("Talk to Codex for a bit."),
            Some(Route::Enter("codex"))
        );
        assert_eq!(explicit("Go back to Familiar!"), Some(Route::Local));
        assert_eq!(
            explicit("Ask Anti-gravity, why?"),
            Some(Route::Ask("agy", "why?".into()))
        );
        for text in [
            "Do not ask Claude about that",
            "What if I ask Claude?",
            "Ask Claudia for lunch",
            "Ask Claude-dev to check",
            "Launch a Codex agent",
            "What did Claude say?",
        ] {
            assert_eq!(explicit(text), None)
        }
    }
}
