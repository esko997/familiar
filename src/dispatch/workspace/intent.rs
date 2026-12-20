//! Only parse explicit requests, never clauses from the task, chat history
//! or model output. New names stay literal. Existing targets can be fuzzy.
use super::super::intent::{cut, request, split_task, strip};

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Request {
    pub host: Option<String>,
    pub in_space: Option<String>,
    pub in_tab: Option<String>,
    pub space: Option<String>,
    pub tab: Option<String>,
    pub harness: Option<&'static str>,
    pub name: Option<String>,
    pub heard_harness: Option<String>,
    pub task: Option<String>,
}

pub const HELP: &str =
    "Try 'Create a space called Workshop with a tab called Sensors and a Codex agent named Scout.'";

fn lead(mut s: &str) -> &str {
    for prefixes in [
        &["a", "an", "the"][..],
        &["new"],
        &["side2", "side 2", "side two"],
    ] {
        s = strip(s, prefixes).unwrap_or(s);
    }
    s
}

fn clean(s: &str) -> &str {
    s.trim_matches([' ', ',', '.', '!', '?', '"', '“', '”'])
}

fn named(s: &str) -> bool {
    strip(s, &["called", "named", "name"]).is_some()
}

pub(super) fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-()".contains(c))
        && value.chars().any(char::is_alphanumeric)
}

fn set(field: &mut Option<String>, value: &str) -> Option<()> {
    let value = clean(value);
    if field.is_some() || !valid_name(value) {
        return None;
    }
    *field = Some(value.to_string());
    Some(())
}

fn harness(s: &str) -> Option<(&'static str, &str)> {
    // Dictation sometimes turns the article in “an A G Y agent” into a
    // preposition. Consume it only before the spelled harness and noun,
    // never before a host or other location.
    if let Some(rest) = strip(s, &["in", "on"])
        && let Some(rest) = strip(rest, &["a gy", "a g y", "agy", "a.g.y."])
        && let Some(rest) = strip(rest, &["agent shell", "agent", "shell"])
    {
        return Some(("agy", rest));
    }
    for (label, words) in [
        ("codex", &["codex", "code x", "codecs"][..]),
        ("claude", &["claude", "claud", "cloud", "clawed"]),
        (
            "agy",
            &[
                "a.g.y.", "a.g.y", "agy", "a g y", "a gy", "g y", "gy", "aggie",
            ],
        ),
    ] {
        if let Some(tail) = strip(s, words) {
            if let Some(rest) = strip(tail, &["agent shell", "agent", "shell"]) {
                return Some((label, rest));
            }
            if named(tail) && strip(s, &[label]).is_some() {
                return Some((label, tail));
            }
        }
    }
    None
}

fn clauses(s: &str, task: Option<&str>) -> Option<Request> {
    let mut r = Request::default();
    let mut rest = s;
    if let Some(tail) = strip(
        lead(s),
        &[
            "space tab and shell",
            "space, tab, and shell",
            "space, tab and shell",
            "space tab and agent",
        ],
    ) {
        r.space = Some("Familiar".into());
        r.tab = Some("Tasks".into());
        r.harness = Some("codex");
        rest = tail;
    }
    while !rest.is_empty() {
        let before = rest.len();
        let s = lead(strip(rest, &["create", "start", "launch", "add"]).unwrap_or(rest));
        let (kind, tail) = harness(s).or_else(|| {
            [
                "on",
                "in",
                "under",
                "space",
                "workspace",
                "tab",
                "agent shell",
                "shell",
                "agent",
            ]
            .into_iter()
            .find_map(|k| strip(s, &[k]).map(|tail| (k, tail)))
        })?;
        if matches!(kind, "in" | "under")
            && strip(tail, &["a new tab", "a new space", "new tab", "new space"]).is_some()
        {
            rest = tail;
            continue;
        }
        let (value, next) = cut(tail, &["with", "and", "on", "in", "under"])
            .map_or((tail, ""), |(value, _)| {
                (value, tail[value.len()..].trim_start_matches([' ', ',']))
            });
        let name = strip(value, &["named", "called", "name"]).unwrap_or(value);
        match kind {
            "space" | "workspace" => set(&mut r.space, name)?,
            "tab" => set(&mut r.tab, name)?,
            "on" if r.harness.is_some()
                && r.name.is_none()
                && cut(value, &["named", "called", "name"]).is_some() =>
            {
                let (host, name) = cut(value, &["named", "called", "name"])?;
                set(&mut r.host, host)?;
                set(&mut r.name, name)?;
            }
            "on" => set(&mut r.host, value)?,
            "in" | "under" => {
                let value = strip(value, &["the"]).unwrap_or(value);
                let value = strip(value, &["space", "workspace"]).unwrap_or(value);
                if r.harness.is_some() && r.tab.is_none() && r.space.is_none() {
                    set(&mut r.in_tab, value)?;
                } else {
                    set(&mut r.in_space, value)?;
                }
            }
            _ => {
                if r.harness.is_some() {
                    return None;
                }
                if matches!(kind, "codex" | "claude" | "agy") && strip(s, &[kind]).is_none() {
                    r.heard_harness = Some(clean(&s[..s.len() - tail.len()]).to_owned());
                }
                r.harness = Some(match kind {
                    "claude" => "claude",
                    "agy" => "agy",
                    _ => "codex",
                });
                if !value.is_empty() {
                    if !named(value) {
                        return None;
                    }
                    set(&mut r.name, name)?;
                }
            }
        }
        rest = strip(next, &["with", "and"]).unwrap_or(next);
        if rest.len() >= before || (!next.is_empty() && rest.is_empty()) {
            return None;
        }
    }
    if r.space.is_some() && r.in_space.is_some()
        || r.in_tab.is_some() && (r.tab.is_some() || r.space.is_some())
        || r.harness.is_none() && (task.is_some() || r.space.is_none() && r.tab.is_none())
    {
        return None;
    }
    r.task = task.map(str::to_owned);
    Some(r)
}

pub fn parse(text: &str) -> Option<Result<Request, &'static str>> {
    let command = strip(
        request(text),
        &[
            "create", "start", "launch", "dispatch", "spin up", "spawn", "make",
        ],
    )?;
    let (head, task) = split_task(command);
    let first = lead(head);
    let workspace = strip(first, &["space", "workspace", "tab"]);
    let agent = strip(first, &["agent shell", "agent"]);
    let explicit = cut(
        head,
        &[
            "side2", "side two", "side 2", "agent", "shell", "on", "in", "under", "called", "named",
        ],
    )
    .is_some();
    if !(workspace.is_some() && explicit
        || agent.is_some_and(|s| {
            named(s) || cut(s, &["new tab", "new space", "named", "called"]).is_some()
        })
        || harness(first).is_some()
        || cut(first, &["agent named", "agent called", "agent name"]).is_some()
        || strip(first, &["shell named", "shell called"]).is_some())
    {
        return None;
    }
    Some(clauses(clean(head), task).ok_or(HELP))
}
