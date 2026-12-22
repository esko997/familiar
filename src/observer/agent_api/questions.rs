//! A question is bound to a particular boot, session and ordered prompt.
//! A read never grants permission to answer. Batched or multi-select prompts
//! are read-only here. SIDE2 itself can answer them in full.
use super::*;
use crate::observer::Agent;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Part {
    question: String,
    #[serde(default)]
    options: Vec<Value>,
    #[serde(default)]
    multi_select: bool,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Prompt {
    daemon_id: String,
    session_id: String,
    prompt_epoch: String,
    prompt_id: String,
    question: String,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    questions: Vec<Part>,
    #[serde(default)]
    multi_select: bool,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}

fn safe(s: &str, limit: usize) -> bool {
    !s.trim().is_empty() && s.len() <= limit && !s.chars().any(|c| {
        c.is_control()
            || matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}')
    })
}

impl Prompt {
    fn valid(&self, snap: &Snapshot) -> bool {
        self.daemon_id == snap.daemon_id
            && id(&self.prompt_epoch)
            && id(&self.prompt_id)
            && safe(&self.question, 4096)
            && self.options.len() <= 32
            && self.options.iter().all(|s| safe(s, 512))
            && self.questions.len() <= 8
            && self.questions.iter().all(|q| {
                safe(&q.question, 4096)
                    && q.options.len() <= 32
                    && q.options
                        .iter()
                        .all(|v| v["label"].as_str().is_some_and(|s| safe(s, 512)))
            })
            && self.questions.first().is_none_or(|q| {
                q.question == self.question
                    && q.options
                        .iter()
                        .map(|v| v["label"].as_str())
                        .eq(self.options.iter().map(|s| Some(s.as_str())))
            })
    }
    fn selectable(&self) -> bool {
        (1..=9).contains(&self.options.len())
            && !self.multi_select
            && self.questions.len() <= 1
            && !self.questions.iter().any(|q| q.multi_select)
            && self
                .fields
                .get("schema_version")
                .is_none_or(|v| *v == 1 || (*v == 2 && self.questions.len() == 1))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Question {
    host: String,
    epoch: String,
    session_ref: String,
    agent: String,
    prompt: Prompt,
}
pub struct Choice {
    question: Question,
    index: usize,
}
impl Question {
    /// Includes V2 option descriptions and order. No prompt text enters the reference.
    pub fn key(&self) -> String {
        let encoded = json!([self.host, self.epoch, self.session_ref, self.prompt]);
        format!("{:x}", Sha256::digest(encoded.to_string().as_bytes()))
    }
    pub fn options(&self) -> Option<String> {
        let options = &self.prompt.options;
        if self.prompt.questions.len() > 1 || !(1..=9).contains(&options.len()) {
            return None;
        }
        let speech = options
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join(" ");
        (speech.len() <= 400).then_some(speech)
    }
    pub fn parts(&self) -> Vec<&str> {
        if self.prompt.questions.is_empty() {
            return vec![&self.prompt.question];
        }
        self.prompt
            .questions
            .iter()
            .map(|q| q.question.as_str())
            .collect()
    }
    pub fn read(&self) -> String {
        let mut text = format!(
            "{} on {} asks, {}",
            self.agent, self.host, self.prompt.question
        );
        if self.prompt.selectable() {
            for (index, s) in self.prompt.options.iter().enumerate() {
                text.push_str(&format!(" Option {}. {s}", index + 1));
            }
        } else {
            for part in self.parts().into_iter().skip(1) {
                text.push(' ');
                text.push_str(part);
            }
            text.push_str(" Please answer in SIDE2.");
        }
        text
    }
    pub fn select(self, number: usize) -> Option<Choice> {
        if !self.prompt.selectable() {
            return None;
        }
        let index = number.checked_sub(1)?;
        self.prompt.options.get(index)?;
        Some(Choice {
            question: self,
            index,
        })
    }
}
impl Choice {
    pub fn review(&self) -> String {
        let q = &self.question;
        format!(
            "{} / {} #{}\n{}\nSend option {}\n{}",
            q.host,
            q.agent,
            q.prompt.session_id,
            q.prompt.question,
            self.index + 1,
            q.prompt.options[self.index]
        )
    }
}

struct Page {
    snapshot: Snapshot,
    questions: Vec<Question>,
}

pub struct Questions(HashMap<String, Endpoint>);
impl Questions {
    pub fn open(root: Option<&Path>) -> anyhow::Result<Self> {
        Ok(Self(replies::endpoints(root, "prompts", "prompt")?))
    }
    pub fn enabled(&self) -> bool {
        !self.0.is_empty()
    }
    async fn fetch(label: &str, e: &Endpoint) -> Result<Page, Problem> {
        let host = &e.host;
        let mut ws = e.connect().await.map_err(|_| Problem::Unavailable)?;
        Self::read(label, host, host, &mut ws).await
    }
    async fn read<S: AsyncRead + AsyncWrite + Unpin>(
        label: &str,
        hub: &str,
        host: &str,
        ws: &mut WebSocketStream<S>,
    ) -> Result<Page, Problem> {
        handshake(ws, hub).await?;
        let data = rpc(ws, hub, host, json!({"type":"prompt.list"}), false).await?;
        // Remote listings identify their route. Older direct daemons may
        // omit it, in which case the authenticated connection is the route.
        if (host != hub || data.get("host").is_some()) && data["host"] != host {
            return Err(Problem::Conflict);
        }
        let prompts: Vec<Prompt> =
            serde_json::from_value(data["prompts"].clone()).map_err(|_| Problem::Invalid)?;
        if prompts.len() > 256 {
            return Err(Problem::Invalid);
        }
        let snap = Snapshot::parse(
            host,
            rpc(ws, hub, host, json!({"type":"agent.snapshot"}), false).await?,
        )?;
        let mut result = vec![];
        let mut ids = std::collections::HashSet::new();
        for prompt in prompts {
            if !prompt.valid(&snap)
                || !ids.insert((prompt.prompt_epoch.clone(), prompt.prompt_id.clone()))
            {
                return Err(Problem::Invalid);
            }
            let session = snap
                .sessions
                .iter()
                .find(|s| s.alive && s.session_id == prompt.session_id)
                .ok_or(Problem::Conflict)?;
            let agent = if session.name.is_empty() {
                format!("session {}", session.session_id)
            } else {
                session.name.clone()
            };
            result.push(Question {
                host: label.into(),
                epoch: snap.epoch.clone(),
                session_ref: session.session_ref.clone(),
                agent,
                prompt,
            });
        }
        Ok(Page {
            snapshot: snap,
            questions: result,
        })
    }
    /// The empty list also needs a verified boot to distinguish closed from
    /// unreachable. Do not cache text and never infer success from an absence.
    pub async fn inspect(&self, label: &str) -> Result<Vec<(Agent, Vec<Question>)>, Problem> {
        let endpoint = self.0.get(label).ok_or(Problem::Unsupported)?;
        let page = Self::fetch(label, endpoint).await?;
        Self::rows(label, page)
    }
    pub(super) async fn routed(
        e: &Endpoint,
        label: &str,
    ) -> Result<Vec<(Agent, Vec<Question>)>, Problem> {
        let mut ws = e.connect().await.map_err(|_| Problem::Unavailable)?;
        let page = Self::read(label, &e.host, label, &mut ws).await?;
        Self::rows(label, page)
    }
    fn rows(label: &str, page: Page) -> Result<Vec<(Agent, Vec<Question>)>, Problem> {
        let snap = &page.snapshot;
        let boot = format!("{}/{}", snap.daemon_id, snap.epoch);
        let agents = observe::project(snap, label, &boot)?;
        let mut rows: Vec<_> = agents.into_iter().map(|a| (a, vec![])).collect();
        for q in page.questions {
            let (_, questions) = rows
                .iter_mut()
                .find(|(a, _)| a.identity.session_id.split('/').nth(1) == Some(&q.session_ref))
                .ok_or(Problem::Conflict)?;
            questions.push(q);
        }
        Ok(rows)
    }
    pub async fn list(&self) -> (Vec<Question>, usize) {
        let mut all = vec![];
        let mut failed = 0;
        for r in futures_util::future::join_all(
            self.0
                .iter()
                .map(|(name, e)| timeout(Duration::from_secs(5), Self::fetch(name, e))),
        )
        .await
        {
            match r {
                Ok(Ok(page)) => all.extend(page.questions),
                _ => failed += 1,
            }
        }
        all.sort_by(|a, b| (&a.host, &a.prompt.prompt_id).cmp(&(&b.host, &b.prompt.prompt_id)));
        (all, failed)
    }
    pub async fn answer(&self, choice: &Choice, key: &str) -> Result<(), Problem> {
        let q = &choice.question;
        let e = self.0.get(&q.host).ok_or(Problem::Missing)?;
        let mut ws = e.connect().await.map_err(|_| Problem::Unavailable)?;
        if !Self::read(&q.host, &e.host, &e.host, &mut ws)
            .await?
            .questions
            .contains(q)
        {
            return Err(Problem::Conflict);
        }
        let p = &q.prompt;
        let r=rpc(&mut ws,&e.host,&e.host,json!({"type":"prompt.answer","prompt_id":p.prompt_id,"prompt_epoch":p.prompt_epoch,"option_index":choice.index,"request_id":key}),true).await?;
        if r["status"] == "already_resolved" {
            return Err(Problem::Conflict);
        }
        if r["prompt_id"] != p.prompt_id
            || r["prompt_epoch"] != p.prompt_epoch
            || r["status"] != "answered"
            || r["option_index"] != choice.index
        {
            return Err(Problem::Uncertain);
        }
        Ok(())
    }
}
