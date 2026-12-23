//! Only static categories, durations and counts. No arbitrary strings,
//! client/turn IDs, raw queries, arguments, labels, evidence or model text.
use super::*;
use crate::server::Shared;
use axum::{Json, extract::State};
use std::{collections::VecDeque, sync::Mutex};

#[derive(Default)]
pub(in crate::server) struct Traces(Mutex<VecDeque<Value>>);

pub(in crate::server) async fn traces(State(app): State<Shared>) -> Json<Value> {
    let entries = app.traces.0.lock().unwrap_or_else(|e| e.into_inner());
    Json(json!({"recent":*entries}))
}

pub(super) struct Trace<'a> {
    store: &'a Traces,
    started: i64,
    timer: Instant,
    pub rounds: usize,
    pub reads: usize,
    pub bytes: usize,
    pub stop: Stop,
    steps: Vec<Value>,
}

impl<'a> Trace<'a> {
    pub fn begin(store: &'a Traces) -> Self {
        Self {
            store,
            started: jiff::Timestamp::now().as_second(),
            timer: Instant::now(),
            rounds: 0,
            reads: 0,
            bytes: 0,
            stop: Stop::Cancelled,
            steps: vec![],
        }
    }
    pub fn step(&mut self, action: &'static str, dt: Duration) {
        self.steps
            .push(json!({"round":self.rounds,"action":action,"ms":dt.as_millis()}));
    }
    // Record the actual category handed off to the ordinary turn handler.
    // This describes a selection, never the outcome of an action.
    pub fn direct(&mut self, decision: &Decision) {
        use super::super::Call;
        let action = match decision {
            Decision::Answer(_) => "answer_general",
            Decision::Tool(Call::PublicLookup {}) => "public_lookup",
            Decision::Tool(Call::PendingQuestions { .. }) => "pending_questions",
            Decision::Tool(Call::HandbookSearch { .. }) => "handbook_search",
            Decision::Tool(Call::RecallMemory { .. }) => "recall_memory",
            Decision::Tool(Call::AgentReply { .. }) => "agent_reply",
            Decision::Tool(_) => "review_proposal",
        };
        self.step(action, Duration::ZERO);
    }
    pub fn finish(&mut self, cited: usize) {
        self.steps
            .push(json!({"round":self.rounds,"action":"finish_work","cited":cited}));
    }
    pub fn rejected(&mut self, reason: Stop) {
        self.steps
            .push(json!({"round":self.rounds,"action":"retry_finish","reason":reason}));
    }
    pub fn read(&mut self, read: &Read, dt: Duration, observation: &Observation) {
        self.steps.push(
            json!({"round":self.rounds,"action":read.name(),"purpose":read.purpose(),"subject":read.subject(),
            "ms":dt.as_millis(),"outcome":observation.state,"items":observation.count(),
            "reports":observation.reports,"gaps":observation.gaps}),
        );
    }
}

impl Drop for Trace<'_> {
    fn drop(&mut self) {
        let record = json!({"started_at":self.started,"elapsed_ms":self.timer.elapsed().as_millis(),
            "rounds":self.rounds,"reads":self.reads,"result_bytes":self.bytes,
            "outcome":self.stop,"steps":self.steps});
        let mut store = self.store.0.lock().unwrap_or_else(|e| e.into_inner());
        store.push_front(record);
        store.truncate(32);
    }
}
