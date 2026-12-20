//! Structured Side2 questions only. Each selection is bound to its original
//! host, daemon, agent, question and complete ordered option list.
use super::*;
#[derive(Clone, PartialEq, Eq, Deserialize)]
struct Prompt {
    daemon_id: String,
    session_id: String,
    prompt_epoch: String,
    prompt_id: String,
    question: String,
    options: Vec<String>,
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
    pub fn read(&self) -> String {
        let mut text = format!(
            "{} on {} asks, {}",
            self.agent, self.host, self.prompt.question
        );
        for (index, s) in self.prompt.options.iter().enumerate() {
            text.push_str(&format!(" Option {}. {s}", index + 1));
        }
        text
    }
    pub fn select(self, number: usize) -> Option<Choice> {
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
pub struct Questions(HashMap<String, Endpoint>);
impl Questions {
    pub fn open(root: Option<&Path>) -> anyhow::Result<Self> {
        Ok(Self(replies::endpoints(root, "prompts", "prompt")?))
    }
    pub fn enabled(&self) -> bool {
        !self.0.is_empty()
    }
    async fn fetch(label: &str, e: &Endpoint) -> Result<Vec<Question>, Problem> {
        let host = &e.host;
        let mut ws = e.connect().await.map_err(|_| Problem::Unavailable)?;
        Self::read(label, host, &mut ws).await
    }
    async fn read<S: AsyncRead + AsyncWrite + Unpin>(
        label: &str,
        host: &str,
        ws: &mut WebSocketStream<S>,
    ) -> Result<Vec<Question>, Problem> {
        handshake(ws, host).await?;
        let data = rpc(ws, host, host, json!({"type":"prompt.list"}), false).await?;
        let prompts: Vec<Prompt> =
            serde_json::from_value(data["prompts"].clone()).map_err(|_| Problem::Invalid)?;
        if prompts.is_empty() {
            return Ok(vec![]);
        }
        let snap = Snapshot::parse(
            host,
            rpc(ws, host, host, json!({"type":"agent.snapshot"}), false).await?,
        )?;
        let mut result = vec![];
        for prompt in prompts {
            let safe = |s: &str| {
                !s.trim().is_empty() && !s.chars().any(|c|c.is_control() || matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'))
            };
            if prompt.daemon_id != snap.daemon_id
                || !model::id(&prompt.prompt_epoch)
                || !model::id(&prompt.prompt_id)
                || !(1..=9).contains(&prompt.options.len())
                || prompt.question.len() > 4096
                || !safe(&prompt.question)
                || prompt.options.iter().any(|s| s.len() > 512 || !safe(s))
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
        Ok(result)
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
                Ok(Ok(items)) => all.extend(items),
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
        if !Self::read(&q.host, &e.host, &mut ws).await?.contains(q) {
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
