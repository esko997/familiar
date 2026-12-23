//! Native, bounded tool use. The initial choice may hand one ordinary
//! request back to Familiar. Once any private result exists there is no
//! transition back to public search, ordinary chat, or an action handler.
mod protocol;
mod provider;
mod trace;
use super::{App, Ask, Catalog, Decision, Identity, Value};
use crate::server::awareness::{
    Response, Thinking,
    evidence::{Exact, Observation, Read, Session},
};
use futures_util::future::join_all;
use protocol::{Request, Stage, Step};
use serde::Serialize;
use serde_json::json;
use std::{collections::HashSet, time::Duration};
use tokio::time::{Instant, timeout};
use trace::Trace;
pub(in crate::server) use trace::{Traces, traces};

const MAX_RESULT: usize = 12 * 1024;
const TOTAL_RESULTS: usize = 32 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(4);
const THINKING_HEADROOM: Duration = Duration::from_secs(5);

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Stop {
    Direct,
    Exact,
    Synthesis,
    Cancelled,
    Deadline,
    Expired,
    Provider,
    ModelMismatch,
    Protocol,
    Truncated,
    InvalidArguments,
    InvalidFinish,
    Denied,
    MixedBatch,
    BatchLimit,
    ReadLimit,
    RoundLimit,
    DuplicateId,
    RepeatedRead,
    ContextLimit,
    UnknownSource,
    Ungrounded,
    Unavailable,
}

pub(super) enum Outcome {
    Direct(Decision),
    Work(Response),
}

pub(super) async fn run(
    app: &App,
    client: &Identity,
    input: &Ask,
    history: &[Value],
    catalog: &Catalog,
) -> Outcome {
    let mut trace = Trace::begin(&app.traces);
    let budget = Duration::from_secs(app.upstream.config.timeout.min(20));
    let deadline = Instant::now() + budget;
    let result = timeout(
        budget,
        execute(app, client, input, history, catalog, deadline, &mut trace),
    )
    .await
    .unwrap_or(Err(Stop::Deadline));
    match result {
        Ok((outcome, stop)) => {
            trace.stop = stop;
            outcome
        }
        Err(stop) => {
            trace.stop = stop;
            let text = match stop {
                Stop::Deadline
                | Stop::ReadLimit
                | Stop::RoundLimit
                | Stop::ContextLimit
                | Stop::RepeatedRead
                | Stop::Truncated => {
                    "I couldn't finish checking that. Could you narrow it to one project or agent?"
                }
                Stop::Provider | Stop::ModelMismatch | Stop::Unavailable => {
                    "I couldn't verify that right now. Please try again shortly."
                }
                _ => "I couldn't verify that answer. I haven't taken any action.",
            };
            Outcome::Work(Response::plain(text))
        }
    }
}

fn private_messages(
    input: &Ask,
    catalog: &Catalog,
    session: &Session<'_>,
    adaptive: bool,
) -> Vec<Value> {
    let extra = if adaptive {
        format!(" {}", protocol::ADAPTIVE_PRIVATE)
    } else {
        String::new()
    };
    let prompt = format!(
        "{}{} {} Previous work context: {}",
        protocol::PRIVATE,
        extra,
        catalog.style,
        session.hint(true)
    );
    vec![
        json!({"role":"system","content":prompt}),
        json!({"role":"user","content":input.text}),
    ]
}

async fn execute(
    app: &App,
    client: &Identity,
    input: &Ask,
    history: &[Value],
    catalog: &Catalog,
    deadline: Instant,
    trace: &mut Trace<'_>,
) -> Result<(Outcome, Stop), Stop> {
    let cfg = app.workspace(client).ok_or(Stop::Expired)?;
    let thinking_mode = cfg
        .harness
        .as_ref()
        .map(|h| h.thinking)
        .unwrap_or(Thinking::Off);
    let adaptive = thinking_mode == Thinking::Adaptive;
    let mut session = Session::open(app, cfg, input)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let provider = provider::Provider::new(app, client)?;
    let extra = if adaptive {
        format!(" {}", protocol::ADAPTIVE_INITIAL)
    } else {
        String::new()
    };
    let prompt = format!(
        "{}{} Previous work context: {}",
        protocol::INSTRUCTIONS,
        extra,
        session.hint(false)
    );
    let mut messages = catalog.initial(app, history, &input.text, Some(&prompt));
    if session.active_work() {
        // Ordinary chat history omits private turns. Insert one neutral
        // chronological boundary before the current utterance so follow-ups
        // like "How do you know?" bind to the preceding private work turn
        // instead of an earlier greeting or chat message.
        let insert_at = messages.len().saturating_sub(1);
        messages.insert(
            insert_at,
            json!({"role":"user","content":"[Earlier private work request omitted]"}),
        );
        messages.insert(
            insert_at + 1,
            json!({"role":"assistant","content":"[Answered from private SIDE2 work records. If asked how you know or when it was verified, call work_source.]"}),
        );
    }
    let mut private = false;
    let mut correcting = false;
    let mut thinking_used = false;
    let mut focused_now = false;
    let mut force_final = false;
    let mut ids = HashSet::new();
    let mut requested = HashSet::new();
    for round in 1..=protocol::ROUNDS {
        trace.rounds = round;
        let can_read = !correcting
            && !focused_now
            && !force_final
            && round < protocol::ROUNDS
            && trace.reads < protocol::READS
            && trace.bytes < TOTAL_RESULTS;
        let can_think = adaptive
            && !correcting
            && !thinking_used
            && !focused_now
            && !force_final
            && round < protocol::ROUNDS;
        let stage = if focused_now || force_final {
            if private {
                if focused_now {
                    Stage::FocusedWork
                } else {
                    Stage::Final
                }
            } else {
                Stage::FocusedGeneral
            }
        } else if !private {
            Stage::Initial {
                prior_question: session.prior_question(),
                can_think,
            }
        } else if correcting || (!can_read && !can_think) {
            Stage::Final
        } else {
            Stage::Reading {
                can_read,
                can_think,
            }
        };
        let mut offered = protocol::tools(stage, &session.source_ids());
        if matches!(stage, Stage::Initial { .. }) {
            offered.extend_from_slice(&catalog.tools);
        }
        let single_call = !can_read
            || matches!(
                stage,
                Stage::Final | Stage::FocusedGeneral | Stage::FocusedWork
            );
        let use_focused = match thinking_mode {
            Thinking::Off => false,
            Thinking::Adaptive => focused_now,
            Thinking::AlwaysHigh => true,
        };
        let start = Instant::now();
        let result = provider
            .complete(&messages, &offered, single_call, use_focused)
            .await?;
        trace.model(start.elapsed(), use_focused);
        focused_now = false;
        let rejected = match protocol::step(&result, catalog, &offered, private, &mut ids) {
            Err(Stop::InvalidFinish) => Stop::InvalidFinish,
            Err(stop) => return Err(stop),
            Ok(Step::Direct(decision)) => {
                if matches!(decision, Decision::Answer(_))
                    && crate::server::awareness::needs_evidence(app, client, &input.text)
                {
                    return Err(Stop::Ungrounded);
                }
                trace.direct(&decision);
                return Ok((Outcome::Direct(decision), Stop::Direct));
            }
            Ok(Step::Think(request)) => {
                let think_stage = if private { "post_read" } else { "initial" };
                thinking_used = true;
                trace.thinking_requested = true;
                if !app.tool_harness(client) {
                    return Err(Stop::Expired);
                }
                if round == protocol::ROUNDS {
                    return Err(Stop::RoundLimit);
                }
                if !private
                    && crate::server::awareness::needs_evidence(app, client, &input.text)
                {
                    trace.thinking(think_stage, false, Some("needs_evidence"));
                    let reply = json!({
                        "granted": false,
                        "reason": "needs_evidence",
                        "instruction": "Read the relevant SIDE2 work sources first before answering."
                    })
                    .to_string();
                    messages.push(
                        json!({"role":"assistant","content":null,"tool_calls":[request.message]}),
                    );
                    messages.push(json!({"role":"tool","tool_call_id":request.id,"content":reply}));
                    continue;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining < THINKING_HEADROOM {
                    trace.thinking(think_stage, false, Some("deadline_tight"));
                    force_final = true;
                    let reply = json!({
                        "granted": false,
                        "reason": "deadline_tight",
                        "instruction": "Time is short. Give your best supported answer now using available evidence."
                    })
                    .to_string();
                    messages.push(
                        json!({"role":"assistant","content":null,"tool_calls":[request.message]}),
                    );
                    messages.push(json!({"role":"tool","tool_call_id":request.id,"content":reply}));
                    continue;
                }
                trace.thinking_granted = true;
                trace.thinking(think_stage, true, None);
                focused_now = true;
                let instruction = if private {
                    "Reconcile the verified evidence carefully, then call finish_work with supporting IDs."
                } else {
                    "Think through the problem carefully, then call answer_general."
                };
                let reply = json!({"granted": true, "instruction": instruction}).to_string();
                messages.push(
                    json!({"role":"assistant","content":null,"tool_calls":[request.message]}),
                );
                messages.push(json!({"role":"tool","tool_call_id":request.id,"content":reply}));
                continue;
            }
            Ok(Step::Exact(request)) => {
                let start = Instant::now();
                let action = match request.call {
                    Exact::ReadQuestion { .. } => "read_question",
                    Exact::WorkSource {} => "work_source",
                };
                trace.reads += 1;
                let answer = timeout(READ_LIMIT, session.exact(request.call))
                    .await
                    .map_err(|_| Stop::Deadline)?
                    .map_err(|_| Stop::Unavailable)?;
                if !app.tool_harness(client) {
                    return Err(Stop::Expired);
                }
                if let Some(answer) = answer {
                    trace.step(action, start.elapsed());
                    return Ok((Outcome::Work(answer), Stop::Exact));
                }
                // No open prompt on this verified subject. A question about
                // a past decision may require a different source. Give only
                // the typed miss to the read-only catalog.
                let empty = json!({
                    "state": "no_open_question",
                    "items": [],
                    "coverage": "Pending user prompts only. For past decisions and issues use search_work_history. For current activity use list_agents or read_agent_activity."
                }).to_string();
                trace.bytes += empty.len();
                trace.step("no_open_question", start.elapsed());
                private = true;
                messages = private_messages(input, catalog, &session, adaptive);
                messages.push(
                    json!({"role":"assistant","content":null,"tool_calls":[request.message]}),
                );
                messages.push(json!({"role":"tool","tool_call_id":request.id,"content":empty}));
                continue;
            }
            Ok(Step::Finish(finish)) => {
                let cited = finish.sources.len();
                if let Some(answer) = session.finish(finish.answer, finish.sources) {
                    trace.finish(cited);
                    return Ok((Outcome::Work(answer), Stop::Synthesis));
                }
                Stop::UnknownSource
            }
            Ok(Step::Reads(mut calls)) => {
                if !can_read || trace.reads + calls.len() > protocol::READS {
                    return Err(Stop::ReadLimit);
                }
                for call in &mut calls {
                    session.bind(&mut call.call);
                    if !requested.insert(call.call.clone()) {
                        return Err(Stop::RepeatedRead);
                    }
                }
                if !private {
                    // Don't mix previous chat with evidence. Preserve only
                    // this utterance, typed pointers and fixed style hints.
                    private = true;
                    messages = private_messages(input, catalog, &session, adaptive);
                }
                read_batch(&mut session, &calls, trace, &mut messages).await?;
                if !app.tool_harness(client) {
                    return Err(Stop::Expired);
                }
                continue;
            }
        };
        // Correct only a rejected final response. No retries of actions,
        // failed reads, mixed batches or invalid envelopes. Do not include
        // rejected model text or arguments in the next prompt.
        if correcting || round == protocol::ROUNDS {
            return Err(rejected);
        }
        correcting = true;
        trace.rejected(rejected);
        let prompt = messages[0]["content"].as_str().ok_or(Stop::Protocol)?;
        messages[0]["content"] = json!(format!(
            "{prompt} Your last answer failed validation. Call finish_work once. Put only plain speech in answer. Put the unique supporting IDs in sources. State what the reports cannot verify. Never infer a negative outcome from silence."
        ));
    }
    Err(Stop::RoundLimit)
}

// A valid batch can be larger than the concurrency window. Validate all of
// it before scheduling any work. All waves share one immutable roster and
// the same subject binding. None may consume the results of a sibling.
async fn read_batch(
    session: &mut Session<'_>,
    calls: &[Request],
    trace: &mut Trace<'_>,
    messages: &mut Vec<Value>,
) -> Result<(), Stop> {
    let first = trace.reads == 0;
    messages.push(json!({"role":"assistant","content":null,
        "tool_calls":calls.iter().map(|r|&r.message).collect::<Vec<_>>()}));
    let mut completed = Vec::with_capacity(calls.len());
    for window in calls.chunks(protocol::CONCURRENT) {
        let mut pending = Vec::with_capacity(window.len());
        for request in window {
            trace.reads += 1;
            let serial = trace.reads;
            let session = &*session;
            pending.push(async move {
                let start = Instant::now();
                let value = match timeout(READ_LIMIT, session.read(&request.call, serial)).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) => Observation::empty("unavailable"),
                    Err(_) => Observation::empty("timed_out"),
                };
                (start.elapsed(), value)
            });
        }
        // join_all preserves submitted order. Dropping the turn cancels
        // the outstanding futures and prevents any later window starting.
        completed.extend(join_all(pending).await);
    }
    for (call, (elapsed, mut observation)) in calls.iter().zip(completed) {
        session.related(&call.call, &mut observation);
        let mut data = observation.data.to_string();
        if data.len() > MAX_RESULT || data.len() + trace.bytes > TOTAL_RESULTS {
            observation = Observation::empty("too_large");
            data = observation.data.to_string();
        }
        trace.bytes += data.len();
        if trace.bytes > TOTAL_RESULTS {
            return Err(Stop::ContextLimit);
        }
        if first {
            let target = (calls.len() == 1 && observation.count() > 0).then_some(&call.call);
            session.set_scope(target);
        }
        trace.read(&call.call, elapsed, &observation);
        messages.push(json!({"role":"tool","tool_call_id":call.id,"content":data}));
        session.record(&call.call, observation);
    }
    Ok(())
}
