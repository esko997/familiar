//! Parse status questions without handing private names to a planner.
//! Scope is independent of the question, so "Does it need input?" can
//! keep the last target, while "Which agents were active?" widens it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum Kind {
    #[default]
    Summary,
    Recent,
    Projects,
    Hosts,
    Attention,
    Working,
    Idle,
    Blocked,
    Details,
    Control,
    Capabilities,
}

#[derive(Default)]
pub(super) struct Question {
    pub kind: Kind,
    pub terms: Vec<String>,
    pub others: bool,
}

pub(super) fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn number(word: &str) -> Option<&str> {
    match word {
        "zero" => Some("0"),
        "one" => Some("1"),
        "two" => Some("2"),
        "three" => Some("3"),
        "four" => Some("4"),
        "five" => Some("5"),
        "six" => Some("6"),
        "seven" => Some("7"),
        "eight" => Some("8"),
        "nine" => Some("9"),
        s if s.bytes().all(|b| b.is_ascii_digit()) => Some(s),
        _ => None,
    }
}

pub(super) struct Utterance {
    tokens: Vec<String>,
    phrase: String,
}
impl Utterance {
    pub(super) fn new(text: &str) -> Self {
        let tokens = words(text);
        let phrase = format!(" {} ", tokens.join(" "));
        Self { tokens, phrase }
    }
    fn has(&self, alternatives: &str) -> bool {
        alternatives
            .split_ascii_whitespace()
            .any(|t| self.tokens.iter().any(|w| w == t))
    }
    fn any(&self, phrases: &[&str]) -> bool {
        phrases
            .iter()
            .any(|s| self.phrase.contains(&format!(" {s} ")))
    }
    pub(super) fn terms(&self) -> Vec<String> {
        // Keep project, tab and host names. Speech fillers, request verbs
        // and words describing a dimension aren't part of a label.
        const COMMON: &str = "about across active activity actually agent agents all also am an and any anybody anyone anything are ask at attention
            be been being blocked brief briefing busy by can check connected conversation conversations could current currently shell shells named called
            couldn details did didn do does doing don done else everyone everything federation fleet for from get give going
            guess had has have haven hey hi how host hosts idle in info information input is it its just know last lately hour hours few minutes yesterday earlier available
            latest list live long machine machines me mean meant more most much my name names ones same need needs now of oh ok
            okay on only open or other our out overview peers pending please progress project projects quick really recent so
            recently report right running see server servers session sessions short show side side2 side2d 2d state status
            still stuck summary system task tasks tell that the their them then there these they thing things this those
            thread threads to today too two uh um up update updates us ve waiting was we well were what when where
            which who why with work worked working would yeah you your
            terminal transcript output logs log prompt screen changes changed commits code exactly finished";
        // Keep a spoken number attached to its label before discarding
        // filler words. In particular, never collapse image 1 and image 2.
        let common = |t: &str| COMMON.split_ascii_whitespace().any(|w| w == t);
        let mut terms: Vec<String> = Vec::new();
        let mut tokens = self.tokens.iter().peekable();
        while let Some(token) = tokens.next() {
            // "Side 2" is still the product name, while a numbered
            // machine can be part of a host label.
            if common(token) && !matches!(token.as_str(), "side" | "machine") {
                continue;
            }
            let mut term = token.clone();
            if let Some(number) = tokens.peek().and_then(|t| number(t)) {
                term.push_str(number);
                tokens.next();
            }
            if !common(&term) && (term.len() > 1 || term.bytes().all(|b| b.is_ascii_digit())) {
                terms.push(term);
            }
        }
        terms.sort_unstable();
        terms.dedup();
        terms
    }
    fn referential(&self) -> bool {
        self.has("it its them they their those these")
            || self.any(&[
                "what changed",
                "still idle",
                "that agent",
                "that one",
                "that session",
                "the same",
                "this agent",
                "that project",
                "how long",
                "what about it",
                "still working",
                "tell me more",
                "what did it",
            ])
    }
}

impl Question {
    // Prior status questions only, newest first, stopping at a topic change.
    pub fn parse(text: &str, prior: &[&str]) -> Option<Self> {
        use Kind::*;
        let u = Utterance::new(text);
        let side = u.has("side2 side2d") || u.any(&["side two", "side 2", "side 2d", "side too d"]);
        let attention = u.any(&[
            "need me",
            "needs me",
            "need input",
            "needs input",
            "my input",
            "waiting on me",
            "waiting for me",
            "need my attention",
            "needs my attention",
            "pending input",
        ]);
        let agents = u.has("agent agents fleet codex claude");
        let projects = u.has("projects project");
        let hosts = u.has("hosts host machines servers peers");
        let recent = u.has("recent recently lately activity today yesterday earlier worked")
            || u.any(&[
                "been working",
                "did i work on",
                "last hour",
                "last few",
                "last active",
                "last working",
            ]);
        let request = u.has("how up summary overview attention waiting status working still doing running
            update progress blocked idle busy active check stuck pending report going happening need needs
            briefing list show which any approve tell send stop restart activity recently recent lately
            access see info information details finished read last state");
        let context = !prior.is_empty();
        if !side
            && !agents
            && !attention
            && u.has("news weather forecast story stories recipes jokes headlines sports")
        {
            return None;
        }
        let other = u.has("other else");
        let specific = u.referential() && !u.has("agents projects hosts");
        let follow = context
            && (u.any(&[
                "what about",
                "how about",
                "who else",
                "which ones",
                "what else",
                "and the",
                "tell me more",
                "can you see",
                "do you have access",
            ]) || (specific && (request || u.has("when why where what")))
                || (recent && (projects || u.has("work working things sessions threads tasks")))
                || ((projects || hosts || u.has("sessions threads tasks"))
                    && (request || u.has("what where")))
                || (u.has("who which anyone anybody") && request)
                || u.any(&[
                    "how many",
                    "anything else",
                    "any updates",
                    "any activity",
                    "what changed",
                    "still idle",
                    "still working",
                ]));
        let personal_work = recent
            && (projects
                || u.has("sessions threads")
                || u.any(&["did i work on"])
                || u.any(&[
                    "what have i been working on",
                    "what have we been working on",
                ]))
            && u.has("my i we our");
        if !(side
            || attention
            || follow
            || personal_work
            || (agents && (request || u.has("my our") || recent)))
        {
            return None;
        }
        let kind = if u.has("send approve reject cancel restart stop kill reply message interrupt")
            || u.any(&["tell the agent to", "answer the prompt", "type into"])
        {
            Control
        } else if u.has(
            "terminal transcript output logs log prompt screen changes changed commits code why",
        ) || u.any(&[
            "what did it",
            "what has it",
            "what have they done",
            "what is it working on",
            "what s it working on",
            "how long",
            "tell me more",
            "exactly what",
            "what are they working on",
        ]) {
            Details
        } else if u.has("access capabilities")
            || u.any(&["what can you see", "what do you know about"])
        {
            Capabilities
        } else if attention || u.has("waiting input attention pending") {
            Attention
        } else if recent {
            Recent
        } else if hosts && u.has("which what where connected offline many list") {
            Hosts
        } else if projects && u.has("what which list many all") && !specific {
            Projects
        } else if (u.has("which who any many list show")
            || u.any(&["active agents", "agents are active"]))
            && u.has("working busy active")
        {
            Working
        } else if u.has("which who any many list show") && u.has("idle") {
            Idle
        } else if u.has("which who any many list show") && u.has("blocked stuck") {
            Blocked
        } else {
            Summary
        };
        let mut terms = u.terms();
        // Reconstruct the last explicit scope from user words, never from a
        // model response or a cached status. A broad question resets scope.
        let others = other && terms.is_empty() && kind != Recent;
        if terms.is_empty() && (specific || others) {
            for prev in prior {
                let p = Utterance::new(prev);
                terms = p.terms();
                if !terms.is_empty() || !p.referential() || p.has("agents projects hosts") {
                    break;
                }
            }
        }
        Some(Self {
            kind,
            terms,
            others,
        })
    }
}
