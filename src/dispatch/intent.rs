//! Recognize explicit direct requests only. Keep all recognized but incomplete
//! commands local, including when the speaker cannot authorize a dispatch.

#[derive(Clone, PartialEq, Eq)]
pub enum Intent {
    Launch {
        host: Option<String>,
        place: Option<String>,
        profile: Option<String>,
        task: Option<String>,
    },
    Message {
        existing: bool,
        host: Option<String>,
        name: String,
        text: String,
    },
    LaunchHelp,
    Invalid,
}

impl Intent {
    pub fn existing(&self) -> bool {
        matches!(self, Self::Message { existing: true, .. })
    }
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == ',' || c.is_whitespace())
}

pub(super) fn strip<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| {
        let (head, tail) = s.split_at_checked(prefix.len())?;
        (head.eq_ignore_ascii_case(prefix)
            && (tail.is_empty() || tail.starts_with([',', ':', ' ', '.', '?', '!'])))
        .then(|| tail.trim_start_matches([',', ' ']))
    })
}

// Return the part before a marker and everything after it, with original
// casing preserved. Commas from automatic dictation between clauses are OK.
pub(super) fn cut<'a>(s: &'a str, markers: &[&str]) -> Option<(&'a str, &'a str)> {
    for (i, c) in s.char_indices() {
        if (i == 0 || matches!(c, ' ' | ','))
            && let Some(tail) = strip(s[i..].trim_start_matches([',', ' ']), markers)
        {
            return Some((trim(&s[..i]), tail));
        }
    }
    None
}

pub(super) fn split_task(s: &str) -> (&str, Option<&str>) {
    for (i, c) in s.char_indices() {
        if c == ':' {
            return (trim(&s[..i]), Some(s[i + 1..].trim()));
        }
        if i == 0 || matches!(c, ' ' | ',') {
            let suffix = s[i..].trim_start_matches([',', ' ']);
            if let Some(body) = strip(
                suffix,
                &[
                    "saying",
                    "with the task",
                    "tasked with",
                    "have it",
                    "ask it to",
                    "to",
                ],
            ) {
                return (trim(&s[..i]), Some(body.trim_start_matches([':', ' '])));
            }
            if strip(suffix, &["investigating"]).is_some() {
                return (trim(&s[..i]), Some(suffix));
            }
        }
    }
    (trim(s).trim_end_matches(['.', '?', '!']), None)
}

fn direct(s: &str) -> Option<Intent> {
    if strip(
        s,
        &["agent name can be", "name the agent", "call the agent"],
    )
    .is_some()
    {
        return Some(Intent::LaunchHelp);
    }
    let message = strip(s, &["message", "send a message to", "tell", "ask"]);
    let mut s = message.or_else(|| {
        strip(
            s,
            &["start", "dispatch", "launch", "create", "spawn", "spin up"],
        )
    })?;
    for prefixes in [&["a", "an", "the"][..], &["new"]] {
        s = strip(s, prefixes).unwrap_or(s);
    }
    let existing = message.is_some() && strip(s, &["existing"]).is_some();
    if existing {
        s = strip(s, &["existing"])?;
    }
    if message.is_none() {
        // A compound workspace request must never turn into a launch in
        // the default tab, even if part of it sounds like a valid target.
        let side = strip(s, &["side2", "side 2", "side two"]);
        s = side.unwrap_or(s);
        if strip(s, &["space", "tab", "shell"]).is_some()
            && (side.is_some()
                || cut(s, &["agent", "shell", "side2", "side two", "side 2"]).is_some())
            || strip(s, &["agents", "agent shells"]).is_some()
        {
            return Some(Intent::LaunchHelp);
        }
    }
    let s = strip(s, &["agent shell", "agent"])?;
    let (dest, body) = split_task(s);
    let (dest, profile) = cut(dest, &["using profile", "using", "with profile"])
        .map_or((dest, None), |(name, p)| (name, Some(p.to_owned())));
    let (dest, host) = if let Some(rest) = strip(dest, &["on"]) {
        let (name, place) = cut(rest, &["under", "in"])
            .map_or((rest, ""), |(name, _)| (name, trim(&rest[name.len()..])));
        (place, Some(name.to_owned()))
    } else {
        cut(dest, &["on"]).map_or((dest, None), |(name, h)| (name, Some(h.to_owned())))
    };
    if host.as_deref() == Some("") || profile.as_deref() == Some("") || body == Some("") {
        return Some(Intent::Invalid);
    }
    if message.is_some() {
        return Some(match body {
            Some(text) if !dest.is_empty() && profile.is_none() => Intent::Message {
                host,
                existing,
                name: dest.to_owned(),
                text: text.to_owned(),
            },
            _ => Intent::Invalid,
        });
    }
    let place = strip(dest, &["under", "in"]);
    if place == Some("")
        || (place.is_none() && (!dest.is_empty() || host.is_none()))
        || place.is_some_and(|p| {
            strip(p, &["a new tab", "a new space", "new tab", "new space"]).is_some()
        })
    {
        return Some(Intent::LaunchHelp);
    }
    Some(Intent::Launch {
        host,
        place: place.map(str::to_owned),
        profile,
        task: body.map(str::to_owned),
    })
}

pub(super) fn request(text: &str) -> &str {
    let mut s = text.trim();
    for opts in [
        &["hey familiar", "familiar"][..],
        &["please"],
        &["can you", "could you", "would you"],
        &["please"],
    ] {
        s = strip(s, opts).unwrap_or(s);
    }
    s
}

pub fn parse(text: &str) -> Option<Intent> {
    direct(request(text))
}
