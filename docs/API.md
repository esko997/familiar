# HTTP, WebSocket & MCP Reference

## HTTP contract

Use `Authorization: Bearer <token>` on every `/v1` route. The unauthenticated `GET /health` reports liveness and `GET /ready` verifies SQLite access; neither probe runs inference. `GET /v1/status` reports server configuration and advertised capabilities.

```http
POST /v1/turns
Content-Type: application/json
Authorization: Bearer <token>

{"text":"Give me a dreamy chord.","request_id":"demo-1"}
```

The response contains `turn_id`, `conversation_id`, `text`, and optional `sources`, `image_id`, `action_id`, `action_preview`, or `editable`. Supply the returned `conversation_id` on follow-up turns. The optional `request_id` retry key is scoped to the requesting identity: repeating the exact input with the same key returns the committed answer (even across restarts), while a different input returns `409`. Failed calls never commit partial rows.

| Endpoint | Contract |
| --- | --- |
| `GET /health`, `GET /ready` | Unauthenticated liveness and SQLite readiness probes |
| `GET /v1/status` | Server version, model, timezone, voices, and capability flags |
| `GET /v1/dashboard` | Overview, Side2 feed, and recent request timings (`dashboard` scope) |
| `GET /v1/dashboard/conversations` | Latest 50 permitted threads with last-question previews |
| `GET /v1/dashboard/conversations/{owner}/{id}` | Up to 50 turns for a permitted thread |
| `POST /v1/turns` | JSON prompt (up to 8192 bytes of user text) |
| `POST /v1/turns/spoken?voice=af_heart` | Same JSON input as turns; returns short passage + opening audio |
| `GET /v1/conversations` | Recent conversation summaries |
| `GET /v1/conversations/{id}` | Recent exchanges, earliest first |
| `GET /v1/recent` | Shared recent exchanges across linked devices |
| `POST /v1/actions/{id}/confirm` | Empty JSON object `{}`; applies the exact reviewed action once |
| `POST /v1/actions/{id}/cancel` | Empty JSON object `{}`; discards a pending proposal |
| `GET /v1/actions/{id}/receipt` | Inspect delivery status for a dispatch/workspace action |
| `GET /v1/agents`, `PUT /v1/agents` | Read agent status (`agents`) or replace snapshot (`publish`, returns `204`) |
| `GET /v1/agents/attention`, `GET /v1/agents/briefing` | Plain-text attention state or JSON briefing |
| `GET /v1/agents/sessions` | Named Side2 sessions from the direct observer |
| `POST /v1/watches`, `GET /v1/watches`, `GET /v1/watches/next` | Register or inspect agent completion watches |
| `POST /v1/watches/{id}/ack`, `POST /v1/watches/{id}/cancel` | Acknowledge notice or cancel watch |
| `GET /v1/awareness/traces` | Owner-only Phase A tool harness diagnostics |
| `POST /v1/images` | JSON `prompt` (up to 1024 bytes) + optional `request_id`; returns `202` with turn and `image_id` |
| `GET /v1/images`, `GET /v1/images/{id}` | List up to 50 permitted jobs or inspect job metadata |
| `GET /v1/images/{id}/png` | Full PNG when ready (`202` pending, `502` failed) |
| `GET /v1/images/{id}/preview` | 240 × 240 big-endian RGB565 preview (`latest` for caller's newest request) |
| `GET /v1/audio/dialog` | Authenticated WebSocket for one recording, spoken turn, and incremental PCM |
| `GET /v1/audio/listen` | Authenticated WebSocket for live partial captions and final transcript |
| `POST /v1/audio/transcriptions` | Raw WAV body up to 4 MiB; returns JSON with `text` |
| `POST /v1/audio/speech` | JSON `text` (up to 2048 bytes) + optional `voice` from `voice_choices`; returns WAV |
| `GET /v1/firmware/cores3`, `GET /v1/firmware/cores3/image` | Signed 128-byte CoreS3 release header (`404` if disabled) and binary up to 2 MiB |

The server accepts one chat request and one speech operation concurrently. Status codes: `429` busy, `404` missing conversation/image, `503` unconfigured provider, `502` provider failure, `504` timeout (default chat timeout 60 s).

### Live listening

When `GET /v1/status` advertises `live_captions`, open a WebSocket at `/v1/audio/listen` with the same TLS verification and `Authorization: Bearer` header as HTTPS (one socket per recording):

* Stream mono 16 kHz signed little-endian PCM16 binary frames (even lengths 2–8192 bytes, ~5120 bytes/frame; total 10,666–1,920,000 bytes, ~0.33 s to 60 s; complete within 75 s and 1,600 frames including control frames). Silence during a hold does not end recording.
* Server text frames starting with `P` replace the entire provisional caption (e.g., `Phello` displays “hello”). Discard them when the socket closes; never treat partial captions as instructions.
* Send text frame `end` on release and read until a text frame starting with `F` arrives (strip `F` for the final transcript). If the socket fails before `F`, fall back once to `POST /v1/audio/transcriptions`. Disconnecting before `end` abandons capture.

Listening alone never queries the chat model, runs search, or stores history. The server accepts one live capture at a time and retains no audio on disk.

### Streaming voice turns

When `GET /v1/status` advertises `voice_dialog`, open `/v1/audio/dialog` over `wss://` at the start of a hold. It follows the [live listening](#live-listening) flow through the final `F` transcript and keeps the socket open for the reply.

Within 5 seconds of receiving `F`, send one JSON text frame such as:

```json
{"voice":"piper_lessac","conversation_id":"…","request_id":"…"}
```

The `voice` must be advertised by the server. Omit `conversation_id` to start a new thread; optional `request_id` provides replay semantics; optional `revise_id` (with `conversation_id`) edits a pending proposal. Read text and binary frames in order:

| Message | Meaning |
| --- | --- |
| `L` + JSON | Spoken segment (`text`, `rate` in Hz, `bytes`), followed by exactly `bytes` of mono signed little-endian PCM16 in binary frames of up to 8192 bytes |
| `A` + JSON | Turn metadata (`conversation_id`, displayed passage in `text`, and optional `editable`, `action_id`, `action_preview`) |
| `D` | End of playback stream (a text-only answer is valid if synthesis fails) |
| `E` | Turn interrupted or failed; close the socket |

An opening sentence or cached acknowledgement may play **before** `A` (acknowledgements use normal `L` + PCM frames and are omitted from `A`). Default aggregate PCM limit is 2 MiB; clients that recycle playback buffers can pass `"streaming":true` for verbatim readings (display passage stays ≤450 bytes while `L` streams up to 30 minutes / 96 MiB PCM; close to cancel). Never automatically resubmit a turn on another route after submitting—check history or replay with the original `request_id` and identical input.

### Spoken turns

When `GET /v1/status` advertises `spoken_turns`, `POST /v1/turns/spoken?voice=<id>` accepts the same JSON body as `/v1/turns` and occupies the speech slot. Familiar saves the exchange and sources before returning audio, beginning synthesis at the first sentence boundary when streaming.

The response has content type `application/vnd.familiar.spoken` (≤2 MiB):

1. Little-endian `u32` byte length `N` (≤4092, padded with spaces to a multiple of 4).
2. `N` bytes of UTF-8 JSON containing `conversation_id`, `text` (≤450 UTF-8 bytes), and `opening_bytes` (UTF-8 byte length of the spoken prefix).
3. Remaining bytes are one WAV (empty if synthesis failed or exceeded the size limit). Trim leading whitespace after `opening_bytes` and fetch any remainder from `POST /v1/audio/speech` with the same voice.

## MCP server

Configure a stdio MCP client with the binary's absolute path and `mcp` subcommand, passing `FAMILIAR_URL`, `FAMILIAR_TOKEN_FILE`, and (for HTTPS) `FAMILIAR_CA_CERT` in its environment:

```toml
[mcp_servers.familiar]
command = "/absolute/path/to/familiar"
args = ["mcp"]
```

Standard output is reserved for JSON-RPC protocol messages; running `familiar mcp` connects to an existing daemon and opens no ports.

| Tool | Arguments | Effect |
| --- | --- | --- |
| `familiar_status` | none | Reports version, model, timezone, voices, and configured providers |
| `familiar_ask` | `text`, optional `conversation_id`, `request_id` | Sends a prompt and saves a complete exchange |
| `familiar_conversations` | none | Lists up to 50 recent threads with counts and Unix timestamps |
| `familiar_history` | `conversation_id` | Reads the last 50 exchanges in chronological order |
| `familiar_recent` | none | Lists shared recent exchanges across linked devices |
| `familiar_confirm` | `action_id` | Applies a reviewed proposal after explicit user approval |
| `familiar_cancel` | `action_id` | Discards caller's pending proposal |
| `familiar_receipt` | `action_id` | Checks delivery status of a dispatch or workspace action |
| `familiar_agents` | none | Reads current agent states, attention flags, and a short briefing |
| `familiar_sessions` | none | Lists named Side2 agent labels and states (no terminal text) |
| `familiar_watch` | `target` | Registers a one-shot completion watch on a running Side2 session |
| `familiar_watches` | none | Lists caller's active watches and unread notifications |
| `familiar_ack` | `watch_id` | Dismisses a watch notification |
| `familiar_unwatch` | `watch_id` | Cancels an active watch |
| `familiar_draw` | `prompt`, optional `request_id` | Queues an explicit image generation request and saves the turn |
| `familiar_images` | none | Lists permitted image jobs and states without prompts |
| `familiar_image` | `image_id` | Returns an MCP image block when ready, otherwise job metadata |
| `familiar_dashboard` | none | Reads service diagnostics, timings, and agent status (`dashboard` token) |
| `familiar_awareness_traces` | none | Owner-only tool harness diagnostics without conversation text |

Treat model output, search sources, and agent labels as untrusted content. Model context is limited to the eight most recent complete exchanges in the selected conversation.
