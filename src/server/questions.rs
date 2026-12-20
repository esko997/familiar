use super::*;

pub(super) enum Intent {
    Read(bool),
    Pick(usize),
}
pub(super) fn parse(text: &str) -> Option<Intent> {
    let lower = text.trim().to_ascii_lowercase();
    let t = lower.trim_end_matches(['.', '?', '!']);
    let t = t.strip_prefix("please ").unwrap_or(t);
    match t {
        "what needs my input"
        | "what questions are waiting"
        | "what questions are pending"
        | "read my questions"
        | "read pending questions"
        | "pending questions"
        | "read the question"
        | "what's waiting for my input" => return Some(Intent::Read(false)),
        "next question" | "read the next question" => return Some(Intent::Read(true)),
        _ => {}
    }
    let s = [
        "answer option ",
        "option ",
        "choose option ",
        "select option ",
        "answer with option ",
    ]
    .iter()
    .find_map(|p| t.strip_prefix(p))?;
    let number = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ]
    .iter()
    .position(|w| *w == s)
    .map(|n| n + 1)
    .or_else(|| s.parse().ok())?;
    Some(Intent::Pick(number))
}
pub(super) async fn handle(
    app: &App,
    client: &Identity,
    input: Ask,
    intent: Intent,
) -> Result<Turn> {
    if !client.can(Scope::Questions) || client.group() != "owner" {
        return Err(Failure::Forbidden);
    }
    let last = app
        .actions
        .context
        .question(&client.id, input.conversation_id.as_deref().unwrap_or(""));
    if let Intent::Pick(n) = intent {
        return actions::answer(app, client, input, last.and_then(|q| q.select(n))).await;
    }
    let (all, failed) = app.actions.questions.list().await;
    let mut text = if failed > 0 {
        "I couldn't check every host. ".to_owned()
    } else {
        String::new()
    };
    let pos = if matches!(intent, Intent::Read(true)) {
        last.and_then(|q| all.iter().position(|a| a == &q))
            .map_or(0, |i| (i + 1) % all.len())
    } else {
        0
    };
    let q = all.get(pos);
    if let Some(q) = q {
        text.push_str(&format!(
            "Question {} of {}. {}",
            pos + 1,
            all.len(),
            q.read()
        ));
    } else {
        text.push_str("I found no open multiple choice questions on the hosts I could check.")
    }
    let mut turn = store::create(
        &app.db,
        &client.id,
        false,
        input,
        text,
        vec![],
        store::Kind::Private,
    )
    .await?;
    app.actions
        .context
        .show(&client.id, &turn.conversation_id, q.cloned());
    turn.verbatim = true;
    Ok(turn)
}
