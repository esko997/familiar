//! Fast local routing covers ordinary speech and keeps private references
//! out of the public search planner. A native tool handles other phrasings.
use super::ledger::Mode;

pub(super) enum Intent {
    Overview(String),
    Waiting(String),
    More,
    Question(String, bool),
    Options,
    Follow(String),
    Ordinal(usize, bool),
    Source,
    Resume,
    CatchUp,
    Past(&'static str, String),
    Configure(Mode, String),
}

pub(super) fn words(s: &str) -> String {
    s.to_lowercase()
        .replace('’', "'")
        .replace("what's", "what is")
        .replace("who's", "who is")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn between<'a>(s: &'a str, prefixes: &[&str], suffixes: &[&str]) -> Option<&'a str> {
    let rest = prefixes.iter().find_map(|p| s.strip_prefix(p))?;
    suffixes.iter().find_map(|p| rest.strip_suffix(p))
}

fn normalized(input: &str) -> &str {
    let mut s = input;
    for p in [
        "hey familiar ",
        "let s ",
        "lets ",
        "familiar ",
        "could you ",
        "can you ",
        "please ",
        "tell me ",
        "and ",
    ] {
        s = s.strip_prefix(p).unwrap_or(s)
    }
    s.strip_suffix(" please").unwrap_or(s)
}

pub(super) fn setting(text: &str) -> Option<Intent> {
    let input = words(text);
    setting_words(normalized(&input))
}

fn setting_words(s: &str) -> Option<Intent> {
    use Intent::Configure;
    for (p, mode) in [
        ("keep quiet about ", Mode::Quiet),
        ("mute updates for ", Mode::Quiet),
        ("mention at catch up ", Mode::CatchUp),
        ("include in catch up ", Mode::CatchUp),
        ("notify me about changes to ", Mode::Notify),
        ("alert me about changes to ", Mode::Notify),
    ] {
        if let Some(t) = s.strip_prefix(p) {
            return Some(Configure(mode, t.into()));
        }
    }
    if let Some(t) = between(
        s,
        &["mention ", "include "],
        &[" at catch up", " in my catch up", " in catch up"],
    ) {
        return Some(Configure(Mode::CatchUp, t.into()));
    }
    None
}

pub(super) fn parse(text: &str, active: bool) -> Option<Intent> {
    use Intent::*;
    let input = words(text);
    let s = normalized(&input);
    match s {
        "what is everybody working on"
        | "what is everyone working on"
        | "what are my agents working on"
        | "what are the agents working on"
        | "what is everybody doing"
        | "what is everyone up to"
        | "what is everybody up to"
        | "what is everyone doing"
        | "what are we working on"
        | "what are all my agents doing"
        | "what s everybody working on"
        | "whats everybody working on"
        | "what is going on in side2"
        | "what is going on in side 2"
        | "what are the agents doing"
        | "who is working on what"
        | "what are my agents up to"
        | "what is the team working on" => return Some(Overview(String::new())),
        "who else" | "what else" | "next three" | "the next three" | "who else needs me"
        | "keep going"
            if active =>
        {
            return Some(More);
        }
        "who needs me"
        | "which of them needs me"
        | "which ones need me"
        | "does anyone need my input"
        | "does anyone need me"
        | "who needs my attention"
        | "who is waiting on me"
        | "who needs input"
        | "who needs my input"
        | "what needs my attention"
        | "who is waiting for me"
        | "who is blocked"
        | "is anyone waiting on me"
        | "who still needs me" => return Some(Waiting(String::new())),
        "catch me up"
        | "catch me up on work"
        | "what did i miss"
        | "what has changed since i left"
        | "what changed while i was away"
        | "catch me up on my projects" => return Some(CatchUp),
        "where were we" | "where did we leave off" | "where were we with work" | "back to work" => {
            return Some(Resume);
        }
        "what was the question"
        | "what is the question"
        | "what did they ask"
        | "what do they need"
        | "what did it ask"
        | "what was their question"
        | "what are they asking"
        | "read that question"
        | "what were they asking"
        | "what do they need from me"
        | "what are they waiting for" => return Some(Question(String::new(), false)),
        "what are the options"
        | "what are my options"
        | "read the options"
        | "what choices do i have"
        | "what are the choices"
        | "what are my choices"
            if active =>
        {
            return Some(Options);
        }
        "what is the new question" | "read the new question" | "what are they asking now" => {
            return Some(Question(String::new(), true));
        }
        _ if crate::search::asks_for_source(s) => return Some(Source),
        "what was the last update"
        | "what was the last known state"
        | "what was the last report"
        | "what did you last see"
        | "what did you see last time"
        | "what was the last thing you saw" => return Some(Past("progress", String::new())),
        "what is still unresolved" | "what is still open" if active => {
            return Some(Past("open", String::new()));
        }
        "what did we decide" if active => return Some(Past("decision", String::new())),
        "what are they doing"
        | "what are they working on"
        | "tell me more"
        | "more"
        | "how are they doing"
            if active =>
        {
            return Some(Follow(String::new()));
        }
        _ => {}
    }
    // Ask for evidence about a named agent, while leaving unrelated
    // subjects to the usual search and conversation handlers.
    for prefix in [
        "what is the status of ",
        "status of ",
        "what is the latest from ",
        "give me the latest from ",
        "how is it going with ",
        "what is happening with ",
        "what is going on with ",
        "give me an update on ",
    ] {
        if let Some(t) = s.strip_prefix(prefix)
            && !t.is_empty()
        {
            return Some(Overview(t.into()));
        }
    }
    if let Some(t) = between(s, &["what is ", "what are "], &[" working on"]) {
        if matches!(t, "they" | "it" | "we") {
            return Some(Follow(String::new()));
        }
        if !t.is_empty() {
            return Some(Overview(t.into()));
        }
    }
    for (p, kind) in [
        ("what did we decide on ", "decision"),
        ("what did we decide for ", "decision"),
        ("what did we decide about ", "decision"),
        ("what decisions did we make for ", "decision"),
        ("what is still open on ", "open"),
        ("what is still open for ", "open"),
        ("what is unresolved on ", "open"),
        ("what was the last update on ", "progress"),
        ("what was the last report from ", "progress"),
        ("what was the last known state of ", "progress"),
        ("what do you remember about project ", "history"),
        ("show the history of ", "history"),
        ("catch me up on project ", "history"),
        ("catch me up on ", "history"),
    ] {
        if let Some(t) = s.strip_prefix(p) {
            return Some(Past(kind, t.into()));
        }
    }
    if let Some(setting) = setting_words(s) {
        return Some(setting);
    }
    if active {
        // Resolve an explicit ordinal against the spoken list before treating
        // "the second one" as a literal session/project name.
        let question = between(
            s,
            &["what did ", "what does ", "what is ", "what was "],
            &[
                " ask",
                " ask me",
                " want",
                " need",
                " need from me",
                " asking",
                " asking for",
            ],
        );
        let ord = question.unwrap_or_else(|| s.strip_prefix("what about ").unwrap_or(s));
        let ord = ord.strip_prefix("the ").unwrap_or(ord);
        let ord = ord
            .strip_suffix(" one")
            .or_else(|| ord.strip_suffix(" agent"))
            .unwrap_or(ord);
        if let Some(n) = [
            ["first", "1st"],
            ["second", "2nd"],
            ["third", "3rd"],
            ["fourth", "4th"],
            ["fifth", "5th"],
        ]
        .iter()
        .position(|v| v.contains(&ord))
        {
            return Some(Ordinal(n, question.is_some()));
        }
    }
    if let Some(t) = between(s, &["what did "], &[" ask", " ask me"]) {
        return Some(Question(t.into(), false));
    }
    if let Some(t) = s
        .strip_prefix("back to ")
        .or_else(|| s.strip_prefix("go back to "))
    {
        for tail in [
            " what did they ask",
            " what was the question",
            " what do they need",
            " what are they asking",
            " what were they waiting for",
            " what are they waiting for",
            " what were they asking",
        ] {
            if let Some(t) = t.strip_suffix(tail) {
                return Some(Question(t.into(), false));
            }
        }
        if !matches!(t, "familiar" | "muse" | "local") {
            return Some(Follow(t.into()));
        }
    }
    if active {
        if s.split_whitespace()
            .any(|w| matches!(w, "options" | "choices"))
            && s.split_whitespace().all(|w| {
                matches!(
                    w,
                    "options"
                        | "choices"
                        | "the"
                        | "their"
                        | "those"
                        | "these"
                        | "my"
                        | "can"
                        | "could"
                        | "i"
                        | "we"
                        | "you"
                        | "again"
                        | "please"
                        | "were"
                        | "are"
                        | "hear"
                        | "see"
                        | "list"
                        | "read"
                        | "out"
                        | "repeat"
                        | "what"
                        | "remind"
                        | "me"
                        | "of"
                        | "say"
                        | "all"
                        | "them"
                        | "show"
                        | "give"
                )
            })
        {
            return Some(Options);
        }
        if question_followup(s) {
            return Some(Question(String::new(), false));
        }
        for p in [
            "by everybody i meant ",
            "by everyone i meant ",
            "i meant ",
            "just ",
            "what about ",
            "how about ",
            "on ",
        ] {
            if let Some(t) = s.strip_prefix(p)
                && !t.is_empty()
            {
                return Some(Follow(t.into()));
            }
        }
    }
    None
}

// A question can be mentioned without repeating either the speaker or the
// word "question". Resolve that reference locally while the subject is
// active. Never hand the model an empty history and ask it to infer a choice.
fn question_followup(s: &str) -> bool {
    let s = format!(" {s} ");
    let has = |keys: &[&str]| keys.iter().any(|key| s.contains(&format!(" {key} ")));
    if !has(&["what", "which", "remind me", "read me", "repeat"])
        || has(&[
            "if",
            "suppose",
            "imagine",
            "why",
            "should",
            "would",
            "search",
            "news",
            "send",
            "reply",
            "tell them",
            "answer",
            "approve",
            "don t",
            "do not",
            "instead",
            "example",
            "mean by",
        ])
    {
        return false;
    }
    has(&[
        "they asking",
        "they ask",
        "they asked",
        "they want me to",
        "they need me to",
        "they need from me",
        "their question",
        "they waiting for me to",
        "am i being asked",
        "they re asking",
    ]) || (has(&["they", "them", "their"])
        && has(&["need", "want", "waiting on", "waiting for"])
        && has(&["my input", "from me", "choice", "decision", "my approval"]))
}

// Evidence is intentionally missing from ordinary model history. Catch
// personal recollection cues even when they occur in the middle of an
// utterance. Require one unambiguous, actually mentioned subject.
pub(super) fn recollection(text: &str, subject: impl FnOnce() -> Option<String>) -> Option<Intent> {
    let s = format!(" {} ", words(text));
    let has = |keys: &[&str]| keys.iter().any(|key| s.contains(&format!(" {key} ")));
    if has(&[
        "don t",
        "do not",
        "not",
        "never",
        "instead",
        "message",
        "send",
        "tell them",
        "reply",
        "answer",
        "forward",
        "cancel",
        "publish",
        "search",
        "news",
        "create",
        "approve",
        "option",
        "notify",
        "imagine",
        "suppose",
        "if",
    ]) {
        return None;
    }
    if has(&["project", "thread", "agent"])
        && has(&[
            "what do we know",
            "what do you know",
            "what do you remember",
            "what can you tell me about",
            "history of",
        ])
    {
        return Some(Intent::Past("history", subject()?));
    }
    if has(&["question", "questions", "asking"])
        && has(&[
            "back to",
            "get back",
            "return to",
            "remind me",
            "what was",
            "what is",
            "read me",
            "what question",
            "waiting on me",
        ])
    {
        return Some(Intent::Question(subject()?, false));
    }
    if has(&[
        "we",
        "our",
        "did i",
        "remember",
        "remind me",
        "agent",
        "team",
        "crew",
        "project",
    ]) {
        if has(&[
            "agreed",
            "agree on",
            "decide",
            "decided",
            "decision",
            "decisions",
            "settle on",
            "settled on",
            "we chose",
            "we pick",
        ]) {
            return Some(Intent::Past("decision", subject()?));
        }
        if has(&[
            "loose ends",
            "holding up",
            "held up",
            "blocking",
            "outstanding issues",
            "unresolved",
            "left open",
            "open issues",
        ]) {
            return Some(Intent::Past("open", subject()?));
        }
    }
    None
}

// Ambiguous references need a constrained read. Other questions can
// change subjects freely, even immediately after a work answer.
pub(super) fn refers_back(text: &str) -> bool {
    let normalized = words(text);
    let s = format!(" {normalized} ");
    let has = |keys: &[&str]| keys.iter().any(|k| s.contains(&format!(" {k} ")));
    if has(&[
        "search",
        "news",
        "weather",
        "tell them",
        "send",
        "message",
        "approve",
        "choose",
        "reply",
        "answer",
        "publish",
        "cancel",
        "forget",
        "notify",
        "if",
        "imagine",
        "would",
        "should",
        "how to",
        "do not",
        "don t",
    ]) {
        return false;
    }
    has(&[
        "their question",
        "their request",
        "their progress",
        "their status",
        "their decision",
        "their update",
        "those choices",
        "those options",
        "those agents",
        "that report",
        "that update",
        "their blocker",
        "that question",
        "same agent",
        "that decision",
        "that thread",
        "that project",
        "they said",
        "they still",
        "they need",
        "they blocked",
        "they want",
        "they waiting",
        "they decide",
        "they doing",
        "they done",
        "their choices",
        "what they",
        "they did",
        "they made",
        "they finished",
    ]) || (has(&["that", "those", "them", "it"])
        && has(&[
            "repeat",
            "where did",
            "when did",
            "report",
            "again",
            "checked",
            "check on",
            "source",
            "recent",
            "how old",
            "just now",
        ]))
}

// Whole labels only. A project may be called "Maps" while spoken as "the
// map team". Avoid substring selection across overlapping agent names.
pub(super) fn matches(query: &str, name: &str, project: &str, tab: &str, host: &str) -> bool {
    let raw = words(query);
    let mut s = raw.as_str();
    for p in ["just ", "the ", "agent ", "project "] {
        s = s.strip_prefix(p).unwrap_or(s)
    }
    let s = s
        .strip_suffix(" team")
        .or_else(|| s.strip_suffix(" crew"))
        .or_else(|| s.strip_suffix(" agent"))
        .unwrap_or(s);
    if s.is_empty() {
        return false;
    }
    let h = words(host);
    let t = words(tab);
    let proj = words(project);
    let name = words(name);
    [name.as_str(), &proj, &t, &h].into_iter().any(|k| {
        s == k
            || format!("{s}s") == k
            || s == format!("{k} on {h}")
            || s == format!("{k} in {proj}")
            || s == format!("{k} in {t}")
            || s == format!("{k} in {t} on {h}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn related_reads_leave_actions_and_unrelated_questions_alone() {
        for s in [
            "How recent is that report?",
            "Have they made a decision?",
            "Do they still need input?",
        ] {
            assert!(refers_back(s), "{s}");
        }
        for s in [
            "When did they discover Mars?",
            "Tell them they made the cut",
            "What should their status be?",
            "Search the news about it again",
        ] {
            assert!(!refers_back(s), "{s}");
        }
        for s in [
            "Could I hear those choices again?",
            "Read all their options",
            "What were the choices?",
        ] {
            assert!(matches!(parse(s, true), Some(Intent::Options)), "{s}");
            assert!(parse(s, false).is_none());
        }
        assert!(parse("What are the options for travel?", true).is_none());
    }

    #[test]
    fn paraphrases_need_a_live_question_and_an_active_subject() {
        for utterance in [
            "What exactly are they asking me to choose?",
            "Remind me what they need me to decide.",
            "Which choice do they want from me?",
            "What was their question again?",
            "What am I being asked to pick?",
        ] {
            assert!(
                matches!(parse(utterance, true), Some(Intent::Question(t, false)) if t.is_empty()),
                "{utterance}"
            );
            assert!(parse(utterance, false).is_none(), "{utterance}");
        }
        for unrelated in [
            "Tell them what they asked me to say",
            "What should I do if they ask for help?",
            "What do they mean by fusion?",
            "What are they saying on the news?",
            "Imagine what they want me to choose",
        ] {
            assert!(parse(unrelated, true).is_none(), "{unrelated}");
        }
    }
}
