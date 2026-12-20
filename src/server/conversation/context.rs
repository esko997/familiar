//! Ephemeral, per-client conversational pointers. Never cache transcript
//! contents, or use another client’s history to resolve "it".
use super::*;
use crate::observer::{Agent, Identity as Ref};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

type Entries<T> = Arc<Mutex<HashMap<String, (String, Instant, T)>>>;
#[derive(Default)]
pub(in crate::server) struct Context {
    focus: Entries<Ref>,
    question: Entries<crate::observer::agent_api::Question>,
    pending: Entries<Call>,
}

fn remember<T: Send + 'static>(
    entries: &Entries<T>,
    owner: &str,
    thread: &str,
    v: T,
    seconds: u64,
) {
    let expires = Instant::now() + Duration::from_secs(seconds);
    entries
        .lock()
        .unwrap()
        .insert(owner.to_owned(), (thread.to_owned(), expires, v));
    let entries = Arc::downgrade(entries);
    tokio::spawn(async move {
        tokio::time::sleep_until(expires.into()).await;
        if let Some(map) = entries.upgrade() {
            map.lock()
                .unwrap()
                .retain(|_, (_, until, _)| *until > Instant::now());
        }
    });
}
impl Context {
    pub fn show(&self, owner: &str, thread: &str, q: Option<crate::observer::agent_api::Question>) {
        self.question.lock().unwrap().remove(owner);
        if let Some(q) = q {
            remember(&self.question, owner, thread, q, 180)
        }
    }
    pub fn question(
        &self,
        owner: &str,
        thread: &str,
    ) -> Option<crate::observer::agent_api::Question> {
        let map = self.question.lock().unwrap();
        let (id, until, v) = map.get(owner)?;
        (id == thread && Instant::now() < *until).then(|| v.clone())
    }
    pub fn focus(&self, owner: &str, thread: &str, selected: Option<Ref>) {
        if let Some(id) = selected {
            remember(&self.focus, owner, thread, id, 600);
        } else {
            self.focus
                .lock()
                .unwrap()
                .retain(|key, (id, _, _)| key != owner || id != thread);
        }
    }
    pub(super) fn focus_id(&self, owner: &str, thread: &str) -> Option<Ref> {
        let map = self.focus.lock().unwrap();
        let (id, until, v) = map.get(owner)?;
        (id == thread && Instant::now() < *until).then(|| v.clone())
    }
    pub fn resolve(
        &self,
        client: &Identity,
        input: &Ask,
        s: &crate::observer::Snapshot,
        target: &str,
    ) -> Option<Agent> {
        let t = target.trim().to_ascii_lowercase();
        let choices: Vec<_> = if reference(&t) {
            let id = self.focus_id(&client.id, input.conversation_id.as_deref()?)?;
            s.agents.iter().filter(|a| a.identity == id).collect()
        } else if matches!(
            t.as_str(),
            "idle" | "idle agent" | "the idle agent" | "now idle agent" | "last idle"
        ) {
            s.agents.iter().filter(|a| a.state == "idle").collect()
        } else {
            crate::agents::targets(s, target)
        };
        match choices.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        }
    }
    pub fn wait(&self, owner: &str, thread: &str, call: Call) {
        remember(&self.pending, owner, thread, call, 60);
    }
    pub fn continuation(&self, owner: &str, input: &Ask) -> Option<Call> {
        let mut pending = self.pending.lock().unwrap();
        if pending.get(owner).is_some_and(|(thread, expires, _)| {
            Some(thread) == input.conversation_id.as_ref() && *expires > Instant::now()
        }) {
            return pending.remove(owner).map(|(_, _, v)| v);
        }
        None
    }
}
pub(super) fn reference(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "" | "it"
            | "him"
            | "her"
            | "they"
            | "them"
            | "that one"
            | "that agent"
            | "same agent"
            | "the same agent"
            | "previous agent"
            | "last agent"
    )
}
