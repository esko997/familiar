# SIDE2 Integration

Familiar integrates optionally with [SIDE2](https://github.com/esko997/side2) for read-only fleet status, named session lookup, hosted interactive assistants, agent reply summaries, completion watches, scoped agent dispatch, workspace creation, and multiple-choice prompt answers.

For cross-device work continuity and the model-directed SIDE2 read harness, also see:

* [Personal workspace & fleet awareness](awareness.md)
* [Phase A SIDE2 tool harness](tool-harness.md)

## Agent status

Use `familiar agents`, the `familiar_agents` MCP tool, or `GET /v1/agents`. Check `fresh` before reporting activity. Ask “Does anyone need my input?”, “How are my agents doing?”, or “How is the Orchid agent doing?”, with follow-ups like “Does it need input?” or “Which host is it on?” (up to eight consecutive status questions in a thread; an unrelated chat turn resets context).

With conversational routing off, recognized questions use local word and label matching without invoking a model or web search. Reading the endpoint and tapping the CoreS3 envelope create no turns, and the status endpoints carry no agent controls.

The SIDE2 daemon can push its built-in read-only activity view directly to Familiar. Configure the daemon with:

* `SIDE2_ACTIVITY=1`
* `SIDE2_ACTIVITY_URL` — full HTTPS `/v1/agents` endpoint
* `SIDE2_ACTIVITY_TOKEN_FILE` — publish-only token (`publish` scope)
* `SIDE2_ACTIVITY_CA_FILE` — trusted PEM certificate

The daemon sends one complete snapshot every ten seconds via authenticated `PUT /v1/agents` (returning `204`). Only the last snapshot is served, and only for 30 seconds. An unavailable feed cannot establish that no one needs attention; an offline peer contributes to `offline` only.

For recent work, Familiar tracks a last-seen-working timestamp in RAM per connected host, project, and tab label (up to 30 minutes). Observations clear on restart, a 30-second feed gap, or label removal. When fresh, the JSON response includes `recent.window_seconds`, `recent.observed_seconds`, and `recent.agents` (`host`, `project`, `task`, `last_working_seconds_ago`). A recent observation alone never triggers the envelope.

```json
{
  "hosts": ["desktop"],
  "offline": 1,
  "agents": [
    {"host": "desktop", "project": "Orchid", "task": "build", "state": "blocked", "needs_input": true}
  ]
}
```

States are `working`, `idle`, `blocked`, or `unknown`. Each snapshot supports up to 64 unique hosts and 256 agents; unknown fields are rejected. `GET /v1/agents/attention` returns `pending`, `clear`, `watch`, `watch+pending`, or `unavailable` as plain text. `GET /v1/agents/briefing` returns the JSON briefing.

## Named Side2 sessions

Ask “What's going on with the agent shell pocket-dev?” or use `familiar sessions`, `familiar_sessions`, or `GET /v1/agents/sessions`. The optional direct observer adds shell names, tabs, and harnesses to the aggregate view (requires `agents` scope). Duplicate names require a host, project, or tab to disambiguate.

Place these three files in the private connectors directory (`FAMILIAR_CONNECTORS`):

* `observer.json` — `{"url":"wss://hub.example:8786/v2","host":"desktop"}` (exact SIDE2 hub peer ID and URL covered by its certificate).
* `observer-ca.pem` — the hub's trusted CA.
* `observer.token` — dedicated mode `0600` token. For legacy v2, grant `workspace:read` and `term:meta` (plus `fleet:read` and `fleet:route` for connected peers). The observer sends only `fleet.status`, `workspace.get`, and `terminal.list`.

The observer refreshes every six seconds and drops stale views after at most 18 seconds. Only display fields are returned—neither terminal text nor internal session identifiers are exposed.

## Hosted assistants via Side2

“Ask Claude, why is the ocean blue?” routes a single question. “Talk to Codex” pins the backend for that client and thread until “Back to Familiar” switches back. Antigravity also accepts “agy”. Explicit requests skip local chat inference while keeping speech recognition and playback on Familiar. Each hosted assistant keeps its own persistent SIDE2 context across users of its dedicated session.

Use separate, restricted, interactive sessions and review provider permissions/retention before enabling on a shared device. Familiar does not forward local history, memories, or credentials, and stores only private placeholders in its own history. Stopping playback does not stop a remote agent.

Install `assistants-ca.pem`, a mode `0600` `assistants.token`, and `assistants.json` in the connectors folder for a direct SIDE2 host, granting only `agent:observe`, `agent:message:granted`, and `transcript:read` for the exact sessions (populated from an authenticated `agent.snapshot`):

```json
{"url":"wss://lab.example:8786/v2","host":"lab","epoch":"80","space_id":"5",
 "sessions":{"codex":{"session_id":"14","session_ref":"80.2","tab_id":"9"}}}
```

Valid keys are `codex`, `claude`, and `agy`. A daemon restart or replaced session requires rechecking and updating the pins. Add `assistants` to a linked speaker's scopes to opt it in (the owner uses the connector automatically). Check `assistants` on `GET /v1/status`.

## Reading agent replies

With conversational routing, the agent observer, and the optional reply connector enabled, ask “What did garden-dev say?” or follow a named status answer with “What did it conclude?” or “Read the whole reply verbatim.” A named status answer selects that exact SIDE2 session for up to ten minutes on that identity and conversation.

Familiar verifies a fresh direct snapshot before and after reading the transcript tail and accepts only a complete assistant entry from an idle session (up to 32 KiB UTF-8). Summaries run in a separate tool-free request to the trusted model; verbatim mode streams the original Markdown straight to the caller and TTS. History holds only a private placeholder.

To opt in, add `replies.json` to the connectors directory mapping each observer host label to its **direct** WSS daemon:

```json
{"lab":{"url":"wss://lab.example.org:8786/v2","peer_id":"lab-node"}}
```

Install `reply-<host>-ca.pem` and an owner-only `reply-<host>.token` issued on the target with `agent:observe,transcript:read` restricted to that host, then restart Familiar. Keep tokens server-side: anyone using an authorized linked speaker can hear an assistant's reply, including any sensitive content it contains.

## Agent watches

“Please let me know when the pocket-dev agent is done with its current round” previews a one-shot watch; confirm to register it. On CoreS3 0.14+, a quiet mint bell appears on the normal attention poll when notices arrive.

| CLI | MCP | REST |
| --- | --- | --- |
| `familiar watch pocket-dev` | `familiar_watch` | `POST /v1/watches` with `{"target":"pocket-dev"}` |
| `familiar watches` | `familiar_watches` | `GET /v1/watches` or peek at `GET /v1/watches/next` |
| `familiar ack ID` | `familiar_ack` | `POST /v1/watches/{id}/ack` with `{}` |
| `familiar unwatch ID` | `familiar_unwatch` | `POST /v1/watches/{id}/cancel` with `{}` |

Watches require the direct observer and `agents` scope. Voice group approvals recheck every displayed session and register all of them atomically. Watches survive Familiar restarts and conclude on `blocked`, `exited`, or ≥6 seconds of observed idle (connection loss alone never ends a watch; a different daemon identity interrupts tracking). Each identity has at most 24 watches and notices combined; watches expire after 7 days and notifications after 30 days.

## Optional Side2 agent API

Enable the narrower protocol by setting `"use_agent_api":true` and a `peers` map in `observer.json` (or omit `peers` and set `"discover_peers":true` to refresh connected supported hosts every 90 seconds from the authenticated welcome) and replacing its token with `agent:observe` (plus `fleet:route` for peers). The observer uses `agent.snapshot` and `agent.watch` without falling back to legacy reads.

Dispatch is off by default and requires SIDE2's `agent.v1` capability. Each connector uses its own JSON config, mode `0600` token, and pinned CA:

* `dispatch.json`, `dispatch.token`, `dispatch-ca.pem` — launches and messages to agents owned by that credential (`agent:observe`, `agent:launch`, `agent:message:owned`, optional `fleet:route`).
* `existing.json`, `existing.token`, `existing-ca.pem` — named existing agents (`agent:observe`, `agent:message:granted`, optional `fleet:route`, restricted to approved sessions; selected only by the phrase “existing agent”).

Example `dispatch.json`:

```json
{
  "url": "wss://hub.example:8786/v2",
  "host": "desktop",
  "peers": {"lab": "workshop"},
  "defaults": {
    "workshop": {"space": "Orchid", "tab": "Tools", "profile": "review"}
  }
}
```

For a fixed destination, add `"restrict":{"space_id":"3","tab_id":"8"}` to the defaults entry (and `session_id` + `name` for existing agents).

Spoken requests resolve host aliases, tabs, and spoken numbers/initials, showing both heard and resolved targets in the review preview before confirmation. Confirming a launch with a task authorizes one message once the new session is ready. `submitted` reports local submission only—check `familiar receipt ID`, `familiar_receipt`, or `GET /v1/actions/{id}/receipt` on uncertain outcomes; receipt lookups never resubmit. Enable `dispatch` only on trusted clients.

## Side2 workspace creation

With the workspace connector enabled, a single review covers creating spaces, tabs, and named agents:

* “Create a new space called Hardware Experiments on lab with a tab called LED Matrix and a Codex agent named Scout. Have it investigate display drivers.”
* “Create a tab called Sensors in Orchid on lab with a Claude agent named Grove to check the build.”
* “Launch an agy agent named Scope under the Orchid Sensors tab on lab.”
* “Create a space called Greenhouse on lab.”

Place a private `workspace.json` and mode `0600` `workspace.token` beside the dispatch connector (reusing its WSS endpoint and pinned CA):

```json
{
  "hosts": {
    "workshop": {
      "aliases": ["lab"],
      "cwd": "/srv/studio",
      "executables": {
        "codex": "/opt/tools/codex",
        "claude": "/opt/tools/claude",
        "agy": "/opt/tools/agy"
      }
    }
  }
}
```

Use exact peer IDs, existing absolute directories, and verified executables. Restrict the SIDE2 token to the listed hosts with `agent:observe`, `workspace:write`, `term:lifecycle`, and `fleet:route` for remote peers. Familiar exposes only creation and naming of a just-launched agent—never arbitrary commands, flags, or directories from speech. Keep the token server-side and grant `workspace` scope only to trusted devices.

Omitting a harness defaults to Codex; an initial task is passed as a single CLI argument (visible to local process inspection—keep secrets out). Side2 workspace operations run as separate calls; Familiar records completed steps in `workspace_receipts` without storing prompts or agent names. Inspect `familiar receipt ID` for `partial` or `uncertain` outcomes; Familiar never repeats uncertain writes or deletes partial work.

Optional integration test with a local SIDE2 checkout (`agent_pty_fixture` built):

```sh
python3 tests/workspace_side2.py target/release/familiar "$SIDE2_SRC" "$SIDE2_BINARY" "$SIDE2_BUILD/agent_pty_fixture"
```

## Answering Side2 questions

Ask “What needs my input?” and “Next question” to hear pending multiple-choice questions, then say “Answer option two” within three minutes in the same thread. Review the host, session, question, and selected answer before confirming. Changed or expired questions cannot be answered; oversized reviews, terminal prompts, and free-text prompts stay in SIDE2.

Configure a direct host map in `prompts.json` (same format as `replies.json`) with separate `prompt-<host>.token` and `prompt-<host>-ca.pem` files per host granting only `agent:observe`, `prompt:read`, and `prompt:answer`. Enable the `questions` scope on the linked speaker only. The local planner can request a question or propose an option number but never receives question text, options, or a submit tool.
