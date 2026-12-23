# Picking up a conversation across devices

The default workspace uses the original conversation router. The optional
[Phase A tool harness](tool-harness.md) lets a trusted conversational model
inspect selected evidence, combine read tools and choose a spoken answer.
See its [disclosure rules](tool-harness.md#trust-and-disclosure) before enabling it.

## Decision record · 2026-12-22

**Goal.** Ask Inkwell on the Fold what everybody is working on. Ask Orbit on the CoreS3 who needs you. Detour through public news, then return to a particular open question. Each work answer has a checkable source. A changed answer should change what the assistant says.

**Scope.** Evaluate locally with fictional projects first. A separate opt-in pilot can then use read-only access to the personal SIDE2 fleet. No new agent commands, automatic approvals, background speech, model tuning or virtual pet progression.

**Decisions**

- Personal SIDE2 context can travel between explicitly trusted companions. Preserve the credentials and action permissions of each device. Keep ordinary chat handoff separate, with its original limits.
- Follow sessions across every eligible peer advertised by side2d. A hub is a route. Its own sessions receive the same priority as the rest of the fleet. Check for missing peers and duplicate routes to the same daemon.
- Maintain a background work digest. Fresh activity, agent reports and open prompts provide different kinds of evidence. An idle agent may have failed. An active agent's name can be a poor guide to its current work.
- Hold dated progress for 30 days. Keep explicit decisions and unresolved issues until replaced, resolved or forgotten. The original conversations live in SIDE2. Dates on reports record when Familiar observed the report. SIDE2 sometimes gives only a clock time.
- Let a thread stay quiet, appear once at catch-up, or alert via a silent inbox. Default to quiet. A new round of the same agent retains the setting. A different session in the same tab starts fresh.
- Learn preferences privately from clear statements. Allow inspection, correction and forgetting. Publishing to SilverBullet remains a separate reviewed action.

**Invariants.** Keep private work out of ordinary history, public lookups and hosted sessions. Check the exact session and prompt again before reading a question. Changes, lost access, missing evidence and ambiguous references must be audible. Use an independent, bounded worker for summarization. Conversation must still work during a summarizer outage.

**Phases.** First test source identity, corrections, retention and conversation with synthetic workloads. Then measure a small local worker against the conversational model. Review the evidence before enabling a live pilot. Later work can add richer device controls and evaluate initiative with everyday usage.

## Try it locally

From the repository root, use the build budget of the current host. The local tests create a disposable HTTPS instance with fictional SIDE2 peers, model responses, speech and search. They do not read the installed Familiar configuration.

```sh
cargo build --locked --jobs 2
python3 tests/awareness.py target/debug/familiar
python3 tests/awareness_fleet.py target/debug/familiar
python3 tests/measure_digest.py target/debug/familiar --out /tmp/familiar-rules.json
```

For an optional contract test, use a matching SIDE2 source checkout, daemon and inert agent test fixture. This checks a direct daemon and a pair of linked daemons in temporary homes, using a synthetic Codex rollout and an unanswered test prompt on the remote peer. Familiar receives read permissions only. The existing workspace integration test uses the same binaries.

```sh
python3 tests/awareness_side2.py target/debug/familiar "$SIDE2_SOURCE" "$SIDE2D" "$PTY_FIXTURE"
```

For a model evaluation, the same harness accepts a trusted private model endpoint. Use the site's lease procedure when running against another machine. The fixture relays only the test data to the model. Never point a benchmark at a production Familiar service.

```sh
python3 tests/measure_digest.py target/debug/familiar \
  --url http://127.0.0.1:18191/v1 --model qwen3-4b-translate --out /tmp/familiar-worker.json
```

### Local evaluation on 2026-12-22

The pilot used synthetic work, fictional questions, a stub search index and two simulated clients. The optional inference checks used real local models. No user transcripts, live SIDE2 data, phone microphone or production service participated.

**Model choice.** Start with Qwen4 for the conversation and one low-priority worker for the digest. A separate, available Qwen3 4B endpoint is a reasonable candidate for the worker. It was quicker for this job on the tested machines. If sharing the four-slot Qwen4 server, let the same single worker run between interactions. Do not reserve three slots for background tasks. A preference update needs no model at all.

| Report selector | First look at 20 new reports | Replay of all 64 after fixes | Median model call in replay |
| --- | ---: | ---: | ---: |
| Qwen4 35B A3B | 16/20 | 63/64 | 751 ms |
| Qwen3 4B | 15/20 | 64/64 | 310.5 ms |
| Rules only | — | 39/64 | — |

The first 44 reports were used during development. Each case scores the latest selected source sentence for progress, a decision and an unresolved issue, including absence. The output also lists all selected indices so extra records can be inspected. Both models initially retained a withdrawn decision. The service now handles explicit withdrawals. Qwen4 missed a feature rename in the replay. The two machines and workloads differ. Timing covers the classifier HTTP request, excluding the identity check, SIDE2 and the work queue. These small, reused fixtures cannot establish general accuracy.

An earlier set of requests still named Muse after the shared server changed models. Those runs were discarded. The worker now checks the advertised model before sending sentences, rejects a conflicting response label and falls back to local rules on a mismatch. Check the chat provider and its configured model separately before deployment.

| Simultaneous digest requests on four-slot Qwen4 | 0 | 1 | 2 | 3 |
| --- | ---: | ---: | ---: | ---: |
| Median first token | 26 ms | 31 ms | 31 ms | 28 ms |
| Median first speakable sentence | 192.5 ms | 353.5 ms | 384 ms | 480.5 ms |
| Median full reply | 327.5 ms | 529 ms | 528.5 ms | 606.5 ms |

Eight short prompts were repeated for each load in rotating order after warm-up. The first speakable time uses the spoken sentence boundary or the end of the reply. This measures the streaming model path. Transcription, synthesis and audio transport add time. Results under unrelated load or longer prompts will differ.

**Conversational follow-ups.** The initial Maps and Sound conversation matched 14 of 16 checks. The first run with new Comet and Lantern projects and new phrasing matched 11 of 16. In one failure the model invented migration options when asked for the choices. Familiar now rechecks common references directly. For ambiguous references to the last work turn, a constrained tool can pick a type of evidence. It cannot pick a different agent or supply the spoken text. A malformed selection or free-form answer prompts a clarification.

The two revised conversations and a further ten short contextual references matched all 42 checks in each of three runs. Each run included 23 direct responses, 16 model-selected reads and three ordinary answers including public news. Median local text request time across these runs was 13 ms for direct responses and 933 ms for model-selected reads, including the network trip to the model. These are different types of requests. The tests check required and excluded words, source presence, lack of writes and the single allowed public query. They cannot establish conversational quality in everyday use.

To reproduce the model tests, substitute the authorized private endpoint and advertised model below. The capacity probe specifically expects the four-slot Qwen4 backend and checks that the slots are idle before each set. Run only when that load is appropriate.

```sh
for sample in original transfer references
do
    python3 tests/measure_dialogue.py target/debug/familiar \
      --suite "$sample" --url http://127.0.0.1:18190/v1 \
      --model qwen4-35b-a3b-avalon --out "/tmp/familiar-$sample.json"
done
python3 tests/measure_capacity.py --url http://127.0.0.1:18190/v1 \
  --out /tmp/familiar-capacity.json
```

## Enabling fleet awareness

Place `awareness.json` in the server's private connectors directory. For discovery, the [SIDE2 observer](../README.md#optional-side2-agent-api) must have both `use_agent_api` and `discover_peers` enabled. Leave the observer token alone. Supply a second, owner-only `awareness.token` issued by the same hub for `agent:observe,fleet:route,transcript:read,prompt:read`. Use the observer's pinned CA. Do not include answer, command, terminal or administrative grants. The underlying grant allows reading transcripts across this personal fleet. Only issue it when the owner trusts the server with that access.

```json
{
  "fleet": true,
  "learn_preferences": true
}
```

For a **time-limited trial**, also add the integer field `pilot_until` to this object. Set it to a fixed Unix timestamp in seconds at most 48 hours in the future. Match the credential's expiry. Omitting this field enables ordinary persistent storage. For model-assisted classification, include the optional `summarizer` block illustrated below.

- Discovery uses the authenticated `agent_hosts` directory. The reader checks it afresh on live status and question requests. The digest uses the observer's periodically refreshed view, so joining agents can appear in conversation before a progress report arrives. An offline or unsupported peer is reported as a gap. A failed directory lookup cannot establish that the fleet is clear.
- Verify a stable session within the daemon incarnation, the current round, and the exact prompt and options. Multiple routes to a single session count once. A newly arrived agent cannot change the meaning of “the second one” on another trusted device. The conversational order prioritizes questions and blockers, then working agents with recent evidence. Say “Who else?” for the next group.
- Trial records live in `awareness-pilot-<pilot_until>.db` beside the chat database. The SQLite files require rollback journals for atomic commits. Ordinary history receives the same private placeholder and retry fingerprint used for other private requests. Trial preferences, names, reports, notices and references stay in the separate file. Treat both files as private.
- Check `awareness` and `awareness_pilot_until` in each authorized client's status. At the cutoff new work reads, digest collection and personalization stop. A restart cannot extend the window. Expiry leaves the isolated records for review. Stop the server or disconnect the trial and restart before archiving or removing its database. Keep ordinary chat intact. Review any desired import separately.

### Alternative for an explicit subset

For a fixed list of peers with separate direct read credentials, set `hosts` and omit `fleet`. The two configurations are mutually exclusive. This example uses fictional hosts.

```json
{
  "hosts": ["stage", "studio"],
  "learn_preferences": true,
  "summarizer": {
    "url": "http://127.0.0.1:18191/v1",
    "model": "qwen3-4b-translate"
  }
}
```

- Use the labels from the [SIDE2 agent observer](../README.md#named-side2-sessions). Only named hosts with a usable agent API participate. Configure [direct replies](../README.md#reading-agent-replies) with `agent:observe,transcript:read` and [direct prompts](../README.md#answering-side2-questions) with `agent:observe,prompt:read` on those hosts. The pre-existing action path needs its own authority to answer. The digest has no need for `prompt:answer`. A server without direct transcript access can still report activity. Missing direct prompt access is announced as incomplete coverage.
### Shared behavior and privacy

- The owner participates when enabled. Grant `chat` and `awareness` together to each other trusted identity. This is one shared personal workspace. **Every participant can read work, inspect or change personal preferences, configure threads, clear notices and forget saved updates for the group.** Keep tokens separate. This grant adds no ability to send agent messages, approve proposals, publish notes, read full conversations or answer SIDE2 prompts. Existing history, hosted assistants, ordinary recent chat and shared SilverBullet review retain their own permission checks.
- Omit `learn_preferences` or set it to false to disable both learning and application. Omit `summarizer` for rules only. The optional classifier accepts a literal loopback, private IPv4 or IPv6 ULA address ending in `/v1` with no URL credentials, query or fragment. Use loopback or a protected private transport. HTTP is cleartext. Redirects, bearer credentials and ambient proxies are disabled. Treat that model and its logs as private.
- Check `familiar status` for the effective `awareness` flag. Removing a device scope removes that client's access after a restart. Removing the connector stops collection and hides the workspace. Expiration continues when Familiar is running. Disabling the connector retains unexpired data and durable facts in SQLite. Use the review controls before disabling if the intent is deletion.

## Conversation and review with the default router

| Ask Familiar | Evidence or effect |
| --- | --- |
| “What’s everybody working on?” | Open questions first, then active agents. Up to three at a time. “Who else?” continues the original list. |
| “Who needs me?” then “What did the second one want?” | Preserve the spoken order, recheck the original session and read the matching question. A new round, changed options, changed question or closed prompt is called out. |
| “Where were we?” | Resume the most recent work subject across trusted devices when that was the last subject. Otherwise ordinary handoff rules apply. |
| “How do you know?” | Give the observation time and source for the current work subject or use the public search attribution after a news detour. |
| “Back to Sound. What did they ask?” | Retrieve the saved reference and verify it again. Reading a question this way cannot select an answer. |
| “Catch me up on Maps” | Give a dated progress report, decision and unresolved item when available. “What did we decide for Maps?” reads more decisions. |
| “Mention Maps at catch up” | Include changes on demand. A successful stored catch-up consumes the delivered notices. |
| “Notify me about changes to Sound” | Send changes to the shared silent inbox. “Keep quiet about Sound” stops them. |
| “I prefer short answers” | Save a private standing preference. “Actually, I prefer detailed answers instead” updates it. |
| “What do you remember about me?” | Review standing preferences and their dates. “Forget my answer length preference” removes one. “Forget my private preferences” removes all active ones. |

Only clear standing statements about answer length, measurement units, temperature and clock format are learned. The model gets fixed guidance. Temporary requests, quotations and inferred habits do not become permanent settings. Deliberately saving a shared fact still uses the [reviewed SilverBullet flow](../README.md#shared-silverbullet-memory).

```sh
familiar awareness
familiar awareness page "$NEXT_CURSOR"
familiar awareness mode "$THREAD_ID" catch_up
familiar awareness dismiss "$WATCH_ID"
familiar awareness forget "$UPDATE_ID"
```

| HTTP route | Behavior |
| --- | --- |
| `GET /v1/awareness/traces` | Owner only while the tool harness is active. Up to 32 in-memory attempts with timings, evidence counts and outcomes. |
| `GET /v1/awareness` | Configured or discovered peer names in `coverage` (including unavailable peers), nullable `pilot_until`, up to 256 recently observed threads with last state, mode and retry flag, 256 dated updates, preferences, inbox and a nullable next cursor. Use `?before=<next>` for older updates. The last observed state alone cannot establish liveness. |
| `PUT /v1/awareness/threads/{id}` | Require a current thread and a JSON object with `mode` set to `quiet`, `catch_up` or `notify`. Changing mode clears its pending notice. |
| `POST /v1/awareness/inbox/{id}/ack` | Dismiss a shared silent notification using its watch ID. Clients with agent access may also use the existing watch list and acknowledgement route. |
| `DELETE /v1/awareness/updates/{id}` | Remove the item and identical observations of that kind on the same thread. Keep a fingerprint to suppress reimport from overlapping windows. This does not edit SIDE2 or other sources. |

## Evidence and lifetime

The observer maintains thread identity across rounds using the peer, daemon incarnation, session and session reference. A tab name cannot establish identity. The live answer uses a shared 1.8 second deadline for discovery and prompt checks, with up to eight concurrent peer reads. It can fall back to fresh observer status with an explicit gap. A stale report is dated. A report of a successful test remains the agent's claim.

One background task reads at most one session at a time. It checks for active capture, speech and conversation before a transcript read and again before summarizing. A model request already in flight can finish while a new interaction starts. It checks the session on each side of a transcript read and rejects late inference against a changed round or state. A working session needs a visible user boundary. The extraction window is at most 24 entries, four complete assistant messages and 12 eligible sentences. Only selected source sentences enter the ledger. Tool calls, user messages, reasoning, obvious secrets and code blocks are excluded. If the visible user request or an assistant message in the same turn contains a clear phrase such as “don’t save this” or “off the record”, the adapter withholds the entire report. This depends on the visible window and recognized wording. It cannot remove older entries or recognize every private detail an assistant might quote.

The optional background summarizer labels each sentence as progress, a choice, a dependency or irrelevant. It cannot write new claims or call tools. Explicit evidence is required to store a decision or unresolved issue. A malformed or unavailable response falls back to rules, marks a retry and pauses model requests for 30 seconds. Other threads can still use rules. Busy agents are normally rechecked after 45 seconds, idle agents after 10 minutes and degraded results after 90 seconds. A state change makes a session eligible immediately. This is a bounded sample of work, so a fast intermediate turn can be missed.

| Record | Retention |
| --- | --- |
| Spoken order, short references, question fingerprints and source explanations | 20 minutes, up to 24 recent work turns used for lookup. Raw questions and options are read afresh. |
| Silent notices and catch-up entries | One per thread for up to 24 hours, replaced by a later state and checked against fresh activity before delivery. No background audio. |
| Progress | 30 days from observation. Expired items are excluded at read time. Cleanup runs on startup and every five minutes. |
| Decisions and open issues | Until explicitly corrected, resolved or forgotten. Matching `Decision [voice]`, `Withdrawn [voice]`, `Open [art]` and `Resolved [art]` markers disambiguate related updates within a thread. An unlabelled resolution only clears a single unambiguous unlabelled issue. Ambiguous reversals can require manual review. |
| Standing preferences | Until replaced or forgotten. Only eligible authors contribute. No raw preference utterance enters the style instruction. |

Work turns use private placeholders in ordinary history. A replayed request cannot replay an old question. A deliberate return to an older subject needs an identifiable thread. Timestamps are when Familiar saw the evidence, since an upstream transcript may supply only a clock time. In persistent mode, the workspace lives in the existing SQLite file. A trial keeps its records separate. Protect the databases and backups.
