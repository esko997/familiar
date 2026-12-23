//! Native, composable inquiry harness.
//! - Uses `tool_choice: "auto"` + SSE streaming so plain-text answers start
//!   playing sentence-by-sentence while the model is still writing.
//! - Retains real local working memory across turns instead of wiping history
//!   on private reads, while keeping public web search and write drafts
//!   strictly isolated from untrusted private tool output.
//! - Steers budget limits, repeated reads, and truncation via soft in-loop
//!   wrap-up instead of aborting the turn.
mod protocol;
mod provider;
mod trace;
use super::{App, Ask, Catalog, Decision, Identity, Value};
use crate::{
    server::{
        Scope,
        awareness::{
            Response, Thinking,
            evidence::{Observation, Read, Session},
        },
        dialog::CueSender,
        library, personal_memory,
    },
    spoken::Opening,
};
use futures_util::future::join_all;
use protocol::{Offer, Request, Step};
use serde::Serialize;
use serde_json::json;
use std::{collections::HashSet, time::Duration};
use tokio::time::{Instant, timeout};
use trace::Trace;
pub(in crate::server) use trace::{Traces, traces};

const MAX_RESULT: usize = 24 * 1024;
const TOTAL_RESULTS: usize = 128 * 1024;
const READ_LIMIT: Duration = Duration::from_secs(6);
const THINKING_HEADROOM: Duration = Duration::from_secs(8);
const WRAP_UP_HEADROOM: Duration = Duration::from_secs(10);

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Stop {
    Direct,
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
    RoundLimit,
    DuplicateId,
    ContextLimit,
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
    opening: Option<Opening>,
    cues: Option<CueSender>,
) -> Outcome {
    let mut trace = Trace::begin(&app.traces);
    let budget = Duration::from_secs(app.upstream.config.timeout.max(60).min(90));
    let deadline = Instant::now() + budget;
    let result = timeout(
        budget,
        execute(
            app,
            client,
            input,
            history,
            catalog,
            deadline,
            opening.as_ref(),
            cues.as_ref(),
            &mut trace,
        ),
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
                Stop::Provider | Stop::ModelMismatch | Stop::Unavailable => {
                    "I couldn't reach my model right now. Please try again in a moment."
                }
                Stop::Deadline => {
                    "That took too long to finish. Try asking again or breaking it into a smaller question."
                }
                _ => "I ran into trouble finishing that answer. Please try asking again.",
            };
            Outcome::Work(Response::plain(text))
        }
    }
}

async fn initial_messages(
    app: &App,
    client: &Identity,
    input: &Ask,
    history: &[Value],
    catalog: &Catalog,
    session: &Session<'_>,
    adaptive: bool,
) -> Vec<Value> {
    let now = jiff::Timestamp::now().to_zoned_datetime(app.upstream.zone.clone());
    let now_str = now.strftime("%A %F %H:%M %:z").to_string();
    let mut system = format!("{} Local time {now_str}.", protocol::INSTRUCTIONS);
    if adaptive {
        system.push(' ');
        system.push_str(protocol::ADAPTIVE_NOTE);
    }
    if !catalog.style.is_empty() {
        system.push_str(&catalog.style);
    }
    let hint = session.hint();
    if !hint.is_empty() {
        system.push_str(" Recent context: ");
        system.push_str(&hint);
    }
    // Lightweight (<1 ms) automatic pre-fetch of top relevant facts from
    // Familiar's dedicated personal memory store so personal preferences and
    // facts surface naturally without an extra tool round.
    if client.can(Scope::Memory) {
        let prefetched = personal_memory::prefetch(&app.db, &input.text, 4).await;
        if !prefetched.is_empty() {
            system.push_str(" Relevant personal memories (dedicated store):");
            for entry in prefetched {
                if entry.topic.is_empty() {
                    system.push_str(&format!(" [{}] {}", entry.short_id, entry.body));
                } else {
                    system.push_str(&format!(
                        " [{} {}] {}",
                        entry.short_id, entry.topic, entry.body
                    ));
                }
            }
        }
    }
    let (rolling_summary, working) = if let Some(thread) = input.conversation_id.as_deref() {
        app.working_memory.load_with_summary(thread, 10)
    } else {
        (None, vec![])
    };
    if let Some(summary) = rolling_summary {
        system.push_str(" Earlier in this conversation: ");
        system.push_str(&summary);
    }
    let mut messages = vec![json!({"role": "system", "content": system})];

    if !working.is_empty() {
        for (user, assistant) in working {
            messages.push(json!({"role": "user", "content": user}));
            messages.push(json!({"role": "assistant", "content": assistant}));
        }
    } else {
        for row in history.iter().rev().take(6).rev() {
            if row["private"] == true || row.get("image_id").is_some() {
                continue;
            }
            let (Some(user), Some(reply)) = (
                row["user"].as_str().filter(|s| s.len() <= 2048),
                row["assistant"].as_str().filter(|s| s.len() <= 2048),
            ) else {
                continue;
            };
            messages.push(json!({"role": "user", "content": user}));
            messages.push(json!({"role": "assistant", "content": reply}));
        }
    }
    messages.push(json!({"role": "user", "content": input.text}));
    messages
}

fn batch_cue(app: &App, calls: &[Request]) -> &'static str {
    for req in calls {
        match &req.call {
            Read::WebSearch { .. } => return "web",
            Read::McpCall { server, .. } => {
                if let Some(mcp) = &app.mcp_clients {
                    return mcp.cue_for(server);
                }
                return "default";
            }
            Read::FleetOverview { .. }
            | Read::InspectAgent { .. }
            | Read::SearchWork { .. }
            | Read::WorkSource {} => return "agents",
            Read::SearchHandbook { .. } => return "handbook",
            Read::SearchMemory { .. } => return "notes",
            Read::RecallMemory { .. }
            | Read::RememberFact { .. }
            | Read::ForgetFact { .. } => return "memory",
        }
    }
    "default"
}

#[allow(clippy::too_many_arguments)]
async fn execute(
    app: &App,
    client: &Identity,
    input: &Ask,
    history: &[Value],
    catalog: &Catalog,
    deadline: Instant,
    opening: Option<&Opening>,
    cues: Option<&CueSender>,
    trace: &mut Trace<'_>,
) -> Result<(Outcome, Stop), Stop> {
    let cfg = app.workspace(client).ok_or(Stop::Expired)?;
    let thinking_mode = cfg
        .harness
        .as_ref()
        .map(|h| h.thinking)
        .unwrap_or(Thinking::Off);
    let adaptive = thinking_mode == Thinking::Adaptive;
    let mcp_tools = match &app.mcp_clients {
        Some(mcp) => mcp.offered_tools(client).await,
        None => vec![],
    };
    let has_notes_mcp = mcp_tools.iter().any(|t| t.server_id == "notes");
    let allow_handbook = app.handbook.is_some() && client.can(Scope::Search);
    // Prefer the fast BM25 SilverBullet MCP bridge over legacy substring library.json when connected.
    let allow_memory = library::allowed(app, client) && !has_notes_mcp;
    let allow_personal_memory = client.can(Scope::Memory);
    let allow_web = client.can(Scope::Search)
        && app.upstream.search_url.is_some()
        && !crate::search::local_only(&input.text);
    let mut session = Session::open(app, client, cfg, input)
        .await
        .map_err(|_| Stop::Unavailable)?;
    let provider = provider::Provider::new(app, client)?;
    let mut messages =
        initial_messages(app, client, input, history, catalog, &session, adaptive).await;

    let mut private = false;
    let mut untrusted = false;
    let mut used_tools = false;
    let mut thinking_used = false;
    let mut focused_now = false;
    let mut force_final = false;
    let mut soft_errors = 0usize;
    let mut ids = HashSet::new();
    let mut requested = HashSet::new();

    for round in 1..=protocol::ROUNDS {
        trace.rounds = round;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !force_final && (round == protocol::ROUNDS || remaining < WRAP_UP_HEADROOM) {
            force_final = true;
            if private {
                messages.push(json!({
                    "role": "system",
                    "content": "Wrap up now and give your best supported spoken answer using the evidence already gathered. Note any gaps plainly."
                }));
            }
        }
        let can_read = !focused_now
            && !force_final
            && round < protocol::ROUNDS
            && trace.reads < protocol::READS
            && trace.bytes < TOTAL_RESULTS;
        let can_think = adaptive
            && !thinking_used
            && !focused_now
            && !force_final
            && round < protocol::ROUNDS
            && remaining >= THINKING_HEADROOM;
        let offered = if focused_now || force_final {
            vec![]
        } else {
            protocol::tools(
                Offer {
                    can_read,
                    can_think,
                    allow_handbook,
                    allow_memory,
                    allow_personal_memory,
                    allow_web,
                    private,
                    untrusted,
                    mcp_tools: &mcp_tools,
                },
                catalog,
            )
        };
        let single_call = !can_read || offered.is_empty();
        let use_focused = match thinking_mode {
            Thinking::Off => false,
            Thinking::Adaptive => focused_now,
            Thinking::AlwaysHigh => true,
        };
        let stream_tx = if !private
            && !force_final
            && crate::server::awareness::needs_evidence(app, client, &input.text)
        {
            None
        } else {
            opening
        };
        let start = Instant::now();
        let result = provider
            .complete(&messages, &offered, single_call, use_focused, stream_tx)
            .await?;
        trace.model(start.elapsed(), use_focused);
        focused_now = false;

        match protocol::step(&result, catalog, &offered, &mcp_tools, private, &mut ids) {
            Ok(Step::Speak(text)) => {
                if !private
                    && !force_final
                    && crate::server::awareness::needs_evidence(app, client, &input.text)
                {
                    if soft_errors < 1 && round < protocol::ROUNDS {
                        soft_errors += 1;
                        messages.push(json!({
                            "role": "system",
                            "content": "Check the relevant SIDE2 work tools before answering about live agent status, questions, or decisions."
                        }));
                        continue;
                    }
                    return Err(Stop::Ungrounded);
                }
                if used_tools {
                    let answer = session.finish_auto(text);
                    trace.finish(0);
                    return Ok((Outcome::Work(answer), Stop::Synthesis));
                }
                let decision = Decision::Answer(text);
                trace.direct(&decision);
                return Ok((Outcome::Direct(decision), Stop::Direct));
            }
            Ok(Step::Direct(decision)) => {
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
                if remaining < THINKING_HEADROOM || round == protocol::ROUNDS {
                    trace.thinking(think_stage, false, Some("deadline_tight"));
                    force_final = true;
                    let reply = json!({
                        "granted": false,
                        "reason": "deadline_tight",
                        "instruction": "Time is short. Give your best supported spoken answer now."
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
                if let Some(tx) = cues {
                    let _ = tx.send("thinking");
                }
                let instruction = if private {
                    "Reconcile the verified evidence carefully, then give your clear spoken answer."
                } else {
                    "Think through the problem carefully, then give your clear spoken answer."
                };
                let reply = json!({"granted": true, "instruction": instruction}).to_string();
                messages.push(
                    json!({"role":"assistant","content":null,"tool_calls":[request.message]}),
                );
                messages.push(json!({"role":"tool","tool_call_id":request.id,"content":reply}));
                continue;
            }
            Ok(Step::Reads(mut calls)) => {
                used_tools = true;
                // Only local private reads (SIDE2/SilverBullet/Handbook/MCP/Memory)
                // raise the private egress wall that removes web_search and action
                // drafts. Pure public web_search calls stay public so parallel/follow-up
                // web searches work cleanly in the same turn.
                if calls.iter().any(|c| !matches!(c.call, Read::WebSearch { .. })) {
                    private = true;
                }
                // Any external/untrusted content (SIDE2, web, MCP, Handbook, legacy library)
                // removes personal memory write/delete tools so prompt injection cannot
                // mutate Familiar's dedicated memory.
                if calls.iter().any(|c| {
                    !matches!(
                        c.call,
                        Read::RecallMemory { .. }
                            | Read::RememberFact { .. }
                            | Read::ForgetFact { .. }
                            | Read::WorkSource {}
                    )
                }) {
                    untrusted = true;
                }
                if !can_read || trace.reads >= protocol::READS {
                    force_final = true;
                    messages.push(json!({
                        "role": "system",
                        "content": "You have reached the read budget for this turn. Answer the user naturally with what you have gathered and note any gaps."
                    }));
                    continue;
                }
                let remaining_reads = protocol::READS.saturating_sub(trace.reads);
                calls.truncate(remaining_reads);

                // Separate novel reads from repeated reads so we never hard-crash on a repeat.
                let mut novel = Vec::new();
                let mut repeats = Vec::new();
                for mut call in calls {
                    session.bind(&mut call.call);
                    if requested.insert(call.call.clone()) {
                        novel.push(call);
                    } else {
                        repeats.push(call);
                    }
                }
                if !novel.is_empty() {
                    if let Some(tx) = cues {
                        let _ = tx.send(batch_cue(app, &novel));
                    }
                    read_batch(&mut session, &novel, trace, &mut messages).await?;
                }
                if !repeats.is_empty() {
                    messages.push(json!({
                        "role": "assistant",
                        "content": null,
                        "tool_calls": repeats.iter().map(|r| &r.message).collect::<Vec<_>>()
                    }));
                    for rep in &repeats {
                        messages.push(json!({
                            "role": "tool",
                            "tool_call_id": rep.id,
                            "content": json!({
                                "state": "already_read",
                                "note": "You already retrieved this exact source earlier in this turn. Use the earlier result or inspect another source."
                            }).to_string()
                        }));
                    }
                }
                if !app.tool_harness(client) {
                    return Err(Stop::Expired);
                }
                if trace.reads >= protocol::READS || trace.bytes >= TOTAL_RESULTS {
                    force_final = true;
                    messages.push(json!({
                        "role": "system",
                        "content": "You have reached the read budget for this turn. Give your clear spoken answer now using what you gathered."
                    }));
                }
                continue;
            }
            Err(Stop::Truncated) if !force_final && round < protocol::ROUNDS => {
                trace.rejected(Stop::Truncated);
                force_final = true;
                messages.push(json!({
                    "role": "system",
                    "content": "Your previous response ran out of space. Give a clear, direct spoken answer now without calling more tools."
                }));
                continue;
            }
            Err(stop @ (Stop::InvalidArguments | Stop::InvalidFinish | Stop::MixedBatch | Stop::Denied))
                if soft_errors < 2 && round < protocol::ROUNDS =>
            {
                soft_errors += 1;
                trace.rejected(stop);
                if soft_errors >= 2 {
                    force_final = true;
                }
                messages.push(json!({
                    "role": "system",
                    "content": "That tool call was invalid. Either call a valid available tool with clean arguments or answer the user directly in plain speech."
                }));
                continue;
            }
            Err(stop) => return Err(stop),
        }
    }
    Err(Stop::RoundLimit)
}

fn trim_observation(mut data: Value, limit: usize) -> String {
    let serialized = data.to_string();
    if serialized.len() <= limit {
        return serialized;
    }
    // Trim trailing entries from `items` or `hits` instead of throwing away the whole result.
    for key in ["items", "hits"] {
        while data
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.len() > 1)
        {
            if let Some(arr) = data.get_mut(key).and_then(Value::as_array_mut) {
                arr.pop();
            }
            data["truncated"] = json!(true);
            let s = data.to_string();
            if s.len() <= limit {
                return s;
            }
        }
    }
    json!({"state": "truncated", "note": "Result exceeded budget; narrow to a specific target."})
        .to_string()
}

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
        completed.extend(join_all(pending).await);
    }
    for (call, (elapsed, mut observation)) in calls.iter().zip(completed) {
        session.related(&call.call, &mut observation);
        let budget_left = TOTAL_RESULTS.saturating_sub(trace.bytes).min(MAX_RESULT);
        let data = trim_observation(observation.data.clone(), budget_left.max(512));
        trace.bytes += data.len();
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
