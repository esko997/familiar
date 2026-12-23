# A conversation over SIDE2 tools

Phase A is an opt-in server feature. It uses the current turn and speech APIs. It needs no change to side2d, the phone or the CoreS3.

Imagine asking “Is anyone duplicating work?” Two agents have unrelated names. Their statements describe the same offline routing test, one in a park and one for cyclists. A third agent has an open question and no visible report.

1. The model asks for the active agents in SIDE2. Familiar returns a current roster with short IDs, states, counts of open questions and any current progress reports.
2. The model asks for the missing reports in parallel. Familiar verifies each session, screens the statements and returns one structured result per call ID.
3. The model can now explain the possible overlap and the gap in coverage. It cites the items supporting that answer. Familiar checks the IDs, keeps the references for a follow-up and speaks the answer.
4. “What was the third one asking?” can take one model call. Familiar resolves the earlier spoken position, rechecks the exact question and reads it directly. The model never needs the wording or the menu of choices.

The tools can be called in other orders. No phrase in this example selects a work operation in Rust. An ordinary question can go straight to a general answer or the existing public search path. Explicit controls such as approvals, personal settings and notes retain their own checks.

## Responsibilities

| Component | Responsibility |
| --- | --- |
| side2d | Authenticate and route. Provide the advertised `agent_hosts`, `agent.snapshot`, `prompt.list` and bounded `transcript.subscribe` reads. A hub has no priority over another peer. |
| [Familiar's evidence adapter](../src/server/awareness/dialogue/evidence.rs) | Reuse the existing fleet reader and ledger. Deduplicate routes, pin session and prompt identity, bound the data, screen excerpts and report missing coverage. |
| [Familiar's loop](../src/server/conversation/harness.rs) | Offer caller-specific tools, validate a whole batch, execute reads concurrently, feed back structured results, check final citations and stop within the turn budget. |
| [Native tool catalog](../src/server/conversation/harness/protocol.rs) | Describe each input, allowed value and result to the model. Qwen4 chooses how to interpret the request, what evidence to combine and when to finish. |

### What a tool can do

| Tool | Input and result |
| --- | --- |
| `list_agents` | Optional target. Scope `active` includes agents working or waiting. Use `all` for idle agents too, `previous` to revisit the spoken group and `more` to continue the list. Returns at most 16 items with `total`, `truncated`, non-zero `saved_decisions`/`saved_open` counts, and coverage (including named `unreachable_hosts` and `partial_hosts`). |
| `list_waiting_agents` | Optional target. Returns agents blocked or waiting for input. An unverified question count is unknown. |
| `read_agent_activity` | One target. Up to three screened statements from complete assistant messages in a bounded SIDE2 window, or a reason the details are missing. When multiple sessions match, returns `state: "ambiguous"` with up to 8 candidate IDs (`name`, `host`, `tab`, `state`) for immediate disambiguation. |
| `search_work_history` | Optional target, kind, and keyword `query`. Read dated progress, decisions or open issues (`all` samples up to 2 per layer for one subject or 4 per layer fleet-wide; single-kind or `query` searches return up to 12 across the fleet with `total` and `truncated`). A `query` without an explicit target searches the fleet. A historical observation can outlive the activity. |
| `read_question` | First round only. Familiar checks and reads an exact question or its options. A verified absence can lead to a history or activity lookup. Ambiguity, a changed prompt or a live question ends the turn. The tool cannot answer or approve anything. |
| `work_source` | First round only. The server reads its stored source and observation time for a preceding answer. |
| `answer_general` | First round only (or after an initial `request_thinking`). A spoken response for casual greetings, ordinary conversation or general knowledge. |
| `request_thinking` | Optional when `thinking` is `"adaptive"`. Zero arguments (`{}`). Standalone call, at most once per turn, before or after private reads (even after hitting read limits). Grants one focused reasoning pass restricted to `answer_general` (initial) or `finish_work` (post-read). |
| `finish_work` | After private reads only. A short answer with up to eight unique IDs of supporting observations in spoken order. |

Targets can be labels spoken in the current request, IDs returned within this turn, the single prior `focus`, a prior position such as `p2`, or `fleet`. History defaults to the current focus when there is one. A successful first read of one subject sets the default for subsequent reads. A model can widen the scope with target `fleet` or a full roster request. Follow-ups use the same 20-minute private reference store as the [personal workspace](awareness.md). The server remembers the category of a cited report and the order of subjects. It never uses the current sort order to reinterpret a previous ordinal.

When the current focus gives an incomplete picture, the model may need to check an earlier subject. Focused activity and history reads can include up to six earlier names with temporary references such as `r1`..`r6`, and multi-agent questions surface up to four matched known labels in the initial context hint. A reference gives the model a candidate for another read. It needs verified evidence from that read before it can cite that agent.

## Trust and disclosure

Enabling the harness changes which data the conversational model can receive. Review the model host, transport, logs and retention before opting in. The endpoint and its operator must be trusted with personal work. An address check and an advertised model name cannot guarantee how a provider handles data.

- The first request includes the user's words, selected ordinary chat context, a short reference description and a scoped catalog. The user can put private information in the request itself.
- During an investigation the model can see selected work labels, state, counts, dated evidence and screened assistant statements. Ordinary history is removed from these rounds. Live excerpts may replace a relative source path with `[file]`. Durable progress still requires verbatim evidence. Screening is conservative and fallible.
- The private read tools exclude original session IDs, question text, choices, raw transcript windows, other users' words, hidden reasoning and connector tokens. Exact questions go directly to the authorized client and configured speech service.
- Once the investigation begins, only further private reads and `finish_work` are available. Agent messages, approvals, public lookups, hosted assistants, drafts and writes cannot follow a private observation. Even exact question playback must be chosen before seeing reports. A failure never falls back to another provider or to a guessed action.
- Ordinary client history receives private placeholders. The digest and references retain their [existing lifetimes](awareness.md#evidence-and-lifetime). A digest forget operation also suppresses the same sentence during a live read on that thread.
- Evidence checks establish that the model saw the cited items. They cannot prove that its interpretation follows from them. An agent's state alone cannot establish its task or outcome. Treat an unfamiliar comparison as a hypothesis and check its sources.

## Enable on a test service

Start from a working [read-only workspace](awareness.md#enabling-fleet-awareness). Preserve its authorization, host selection, existing fields and the fixed `pilot_until` on a time-limited installation. Merge just this example field into `connectors/awareness.json`.

```json
{
  "harness": {
    "url": "http://127.0.0.1:18190/v1",
    "model": "qwen4-35b-a3b-avalon",
    "thinking": "adaptive",
    "reasoning_budget_tokens": 512
  }
}
```

`thinking` defaults to `"off"` and also supports `"adaptive"` (fast first rounds with an optional single focused pass via `request_thinking`) and `"always_high"` (benchmark baseline). `reasoning_budget_tokens` accepts `32..=1024` and defaults to `512`. Focused passes send top-level `reasoning_effort: "high"` and `reasoning_budget_tokens` alongside `chat_template_kwargs.enable_thinking: true` and `max_tokens: 768 + reasoning_budget_tokens` to keep a full answer reserve. Hidden `reasoning_content` is discarded and never enters speech, history, traces or replayed messages. If fewer than 5 seconds remain in the turn deadline, Familiar denies `request_thinking` with `deadline_tight` and falls back to a final answer with thinking off.

Use `--conversational` and the same `--llm` and `--model` as the chosen harness. The endpoint must use a literal loopback or private IP address, HTTP or HTTPS and a path ending in `/v1`. It must support native function calls, tool results and required tool selection. The service checks `/v1/models` before each model round, disables proxies and redirects for the loop and rejects mismatched response model IDs. The optional digest `summarizer` is a separate choice.

Restart the test service and check `tool_harness` in `familiar status` for an identity with the existing `awareness` grant. No additional SIDE2 permissions are needed. To revert, remove only `harness` and restart. Leaving the field out preserves the existing router. Trial expiry still ends access.

## Execution and diagnosis

Each turn has a wall-clock limit of 20 seconds or the configured provider timeout, whichever is shorter. It has at most six model requests, eight read calls and four concurrent reads. Larger valid batches run in groups of four. A read gets up to four seconds. Concurrent calls share one current roster. Results are returned in call order. Disconnecting drops the pending work.

Model requests and replies are limited to 64 KiB each. Each structured result has a 12 KiB limit and all results together have a 32 KiB limit. Oversize results become explicit gaps. Duplicate IDs, repeated reads, mixed batches, unauthorized calls and malformed requests fail closed. Nested JSON in speech, repeated citations and spoken citation handles fail validation. A rejected final synthesis can have one correction within the same budget. Only the final tool remains available and no rejected text is replayed.

Use `familiar awareness traces`, the owner-only `GET /v1/awareness/traces` endpoint or the `familiar_awareness_traces` MCP tool. The last 32 attempts are held in memory, newest first. Traces contain timing, typed purpose, subject category, evidence counts, gaps, citation count, thinking flags (`thinking_requested`, `thinking_granted`, per-call `thinking: "off"|"high"`, and `request_thinking` stage/grant/denial reason) and outcome (including `truncated` on `finish_reason: "length"`). They omit client identities, names, arguments, source text, speech and model reasoning. Purpose describes the validated operation and its scope.

For a poor answer, check which read the model chose, whether its subject was the group or a previous focus, and how many items contained a report. A direct answer indicates the model skipped the investigation. A handoff such as `public_lookup` or `review_proposal` records the selected path. The ordinary handler remains responsible for its outcome. A roster with three items and one report means the other agents may need activity reads. A model mismatch stops the loop before sending another request. A rejected final response is visible as `retry_finish`.

## Reproduce with fictional data

Run the offline suite with a local binary. The optional [SIDE2 contract test](awareness.md#try-it-locally) also uses actual temporary daemons, direct and routed TLS, and an inert terminal.

```sh
python3 tests/harness.py target/debug/familiar
python3 tests/awareness_side2.py target/debug/familiar "$SIDE2_SOURCE" "$SIDE2D" "$PTY_FIXTURE"
```

To test both direct and routed SIDE2 connections with a real conversational model, append `--url` and `--model` together to the contract test above. This adds two turns per connection with a fictional report and an actual open test prompt. The test checks that the prompt remains open and the inert terminal receives no input.

The separate evaluation below uses a real conversational model with a simulated fleet and no personal histories. Use the host's normal lease procedure for a remote provider. Run one conversation at a time. Read the answers as well as the fact and tool checks. Wording, runtime and routing can vary between runs. The gallery scenario was added after the initial three conversations exposed scope errors. It asks for a pairing recommendation and includes a false premise about a completed recording. A keyword match alone cannot establish that the answer handled uncertainty well.

```sh
for suite in primary transfer crowd gallery
do
  python3 tests/measure_harness.py target/debug/familiar \
    --url http://127.0.0.1:18190/v1 --model qwen4-35b-a3b-avalon \
    --suite "$suite" --out "/tmp/familiar-$suite.json"
done
```

To compare `off`, `adaptive` and `always_high` across unseen fictional conflict, bottleneck, scheduling and greeting scenarios:

```sh
python3 tests/measure_thinking.py target/debug/familiar \
  --url http://127.0.0.1:18190/v1 --model qwen4-35b-a3b-avalon \
  --repeats 2 --budget 512 --out /tmp/familiar-thinking.json
```
