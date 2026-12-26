# Operations, Configuration & Features

Detailed reference for configuring chat models, conversational routing, scoped device credentials, the built-in web dashboard, Switchyard Notes, image generation, SearXNG web search, memory/continuity, daily briefings, and local Generix Handbook lookups.

For SIDE2 fleet connectors see [docs/SIDE2.md](SIDE2.md). For HTTP/WebSocket and MCP schemas see [docs/API.md](API.md). For Podman, TLS, and Switchyard deployment see [deploy/README.md](../deploy/README.md).

## Choosing a chat model

Set `FAMILIAR_MODEL` on the server (or `--model` / the Switchyard `model` parameter) to the exact alias reported by your OpenAI-compatible provider at `/v1/models`. The binary's built-in default is `qwen4-35b-a3b-avalon`. When configured with `muse-glimmer-1.5-30b`, Familiar requests low reasoning effort for both replies and search decisions and allows up to 256 tokens for the search decision. These options affect only Familiar's requests; the choice of chat model leaves the speech workers unchanged.

After switching models, check `familiar status` and test a general question, a spoken reply, and a web lookup with source links. The readiness probe checks database access; a local agent briefing can work even when the chat provider is down.

## Conversational routing

To let a trusted chat model interpret natural speech, run the server with `--conversational`, set `FAMILIAR_CONVERSATIONAL=true`, or use the Switchyard `conversational=true` parameter. The default is off. Verify `conversational` in `familiar status`. Use a provider that supports OpenAI-style automatic function calling with `tool_calls` and a matching finish reason.

Try asking in your own words:

* “Is the Garden Fox agent still busy?” Follow up in the same thread with “Give me a heads up when it wraps up.”
* “Over in the sensors tab on lab, could we get Claude looking into why the display flickers after sleep?”
* “Jot this down in a new Switchyard note titled Garden. Try amber lenses.”

Familiar offers only the tools available to that caller. The default conversational router can check Side2 and use the resulting labels in one follow-up tool call. A request like “Check who's running and notify me when the Orchid agents finish” produces one review for up to five matching rounds. Check the resolved destinations and full text before confirming. Spoken Side2 writes, watches, notes, and drawings require review—a model cannot confirm. Explicit API commands such as `POST /v1/watches` and `POST /v1/images` still submit the requested operation directly.

For an incomplete launch, answer the location question in the same conversation within a minute. To change an editable proposal, hold the preview text on CoreS3 0.19+ and say “Actually, use Codex and call him Sherlock.” You can also use `familiar ask 'Call him Sherlock' -c THREAD --revise-id ACTION` or send `conversation_id` and `revise_id` in a turn. A revision consumes the old approval and merges only the supplied fields. Review the replacement before confirming. If editing fails, start again. Only the client that made the proposal can change or approve it.

Invalid or incomplete tool calls never run. The existing search planner separately checks public lookups using only the current question.

**Default conversational privacy.** Enabling this sends the current utterance, including any names and dictated text, and up to four recent exchanges to the configured chat provider. A status follow-up can include prior user questions. The router can receive a bounded list of agent labels and states. It omits agent replies, raw snapshots, terminal contents, private draft history, image jobs, and connector credentials. User text can itself contain secrets—keep those out of speech and chat. Local project commands, explicit well-formed notes, and some common status requests still bypass inference. When the [private tool harness](tool-harness.md#trust-and-disclosure) is enabled, ordinary work questions go to the model for tool selection, and its private rounds can include screened statements from agents.

**Voice timing.** On the live dialog socket, if neither a reply nor an opening sentence is ready after 1.1 seconds from the voice command, Familiar can play a short neutral acknowledgement. It caches that clip per voice in memory and leaves it out of history. Fast answers skip it. The dashboard plots the first answer audio, with separate timing for acknowledgements. `first_audio_ms` remains the first PCM of either kind; `ack_ms` and `answer_audio_ms` are null when the corresponding audio was never sent. These timings run from the end of capture at the server and exclude speaker buffering on the device.

## Device access

The original owner token keeps its existing conversations, search, and speech access, and can also read agent status. To grant a shared speaker or publisher its own identity, set `FAMILIAR_DEVICES_FILE` or pass `serve --devices-file PATH`. This optional file is read once at startup; changes require a restart.

Create independent random tokens and a private registry outside the repository. The example below refuses to overwrite an existing registry. On separate machines, transfer only the required files privately:

```sh
umask 077
mkdir -p "$HOME/.config/familiar"
cd "$HOME/.config/familiar"
familiar init --token-file cores3.token
familiar init --token-file side2-publisher.token
python3 - <<'PY'
import json
from pathlib import Path
devices = []
for name, scopes in [
    ("cores3", ["chat", "search", "agents"]),
    ("side2-publisher", ["publish"]),
]:
    token = Path(name + ".token").read_text().strip()
    devices.append({"identity": {"id": name, "scopes": scopes}, "token": token})
with open("devices.json", "x") as out:
    json.dump(devices, out)
PY
```

Keep `devices.json` mode `0600` on the server, away from arguments, logs, source control, and deployment manifests. Use stable, unique IDs of 1–48 ASCII letters, digits, underscores, or hyphens. The ID `owner` is reserved. Rotating a token with the same ID preserves that history; reusing an ID for a different device would give it that identity's context.

| Scope | Access |
| --- | --- |
| `chat` | Own turns and follow-ups, audio, voice sockets, and signed firmware |
| `search` | Public web lookup and the configured local Generix Handbook; requires `chat` |
| `memory` | Read and review saved projects and configured shared memories; requires `chat` |
| `awareness` | Share the [personal SIDE2 workspace](awareness.md), read open questions, and manage its private digest, thread notices, and preferences; requires `chat` and the connector |
| `assistants` | Explicitly route to persistent hosted Side2 sessions; requires `chat` and `link_owner` |
| `questions` | Read Side2 choices and confirm answers; requires `chat` and `link_owner` |
| `dispatch` | Request, approve, and reconcile scoped Side2 actions; requires `chat` |
| `workspace` | Review and create Side2 spaces, tabs, and named agents on configured hosts; requires `dispatch` |
| `notes` | Propose and confirm Switchyard note creation and append; requires `chat` |
| `images` | Draw, fetch own results by ID, and preview the newest; requires `chat`. Listing also requires `history` |
| `history` | List and read this identity's stored conversations |
| `agents` | Read the shared status view and ask about it in chat |
| `dashboard` | Read-only service diagnostics, agent feed, and explicitly granted histories or galleries; use alone |
| `publish` | Replace the status snapshot only; incompatible with every other scope |

Each identity has its own conversation IDs and retry keys. The speaker example above can continue its own conversations without listing or downloading history. Server administrators can still read the SQLite database.

## Web dashboard

Open the server's HTTPS root in a browser and sign in with a dedicated read-only dashboard token. No extra port, frontend build, or external assets are required. Verify the certificate before entering a token. Local development on loopback can use HTTP. Never put a token in a URL—the page keeps it in memory and clears the view on sign-out or reload. Only the static sign-in shell and its assets are public.

Create the token with `familiar init --token-file dashboard.token`, add an entry to the [device registry](#device-access), and restart Familiar:

```json
{
  "token": "<private dashboard token>",
  "identity": {"id": "desk", "scopes": ["dashboard"], "history_for": []}
}
```

* **Overview** shows database readiness, configured providers, request timestamps for chat clients, and recent voice latency. A client's last request can be a background check; a sleeping device may be silent. Loading the page never runs inference or probes upstream services.
* **Activity** keeps the last 100 text, speech, and completed recording requests in RAM. Each entry includes the client ID, operation, outcome, and server timings. No prompts, replies, audio, tokens, or raw logs are captured here. Restarting the server clears this list. Voice timings start after capture and exclude device playback; synthesis covers answer clips and can overlap with generation; acknowledgements are timed separately.
* **Agents** shows the current read-only Side2 snapshot, filterable by host, project, task, and requests for input. Stale snapshots expire.
* **Gallery** appears when the token has an `images_for` grant. Open a completed picture to save a PNG. Pictures are fetched on this tab only; leaving the gallery releases the in-memory image URLs.
* **Conversations** is opt-in. Set `history_for` to the specific chat identities whose saved exchanges this credential may read (e.g. `["owner","cores3"]`), including Side2 answers and search sources. The default empty list hides this view. Granting access does not change the original clients' permissions.

The active page refreshes every ten seconds. `GET /v1/dashboard` returns the overview, Side2 feed, and activity (or run `familiar dashboard` with the dashboard token). `GET /v1/dashboard/conversations` lists the latest 50 permitted threads with last-question previews, and `GET /v1/dashboard/conversations/{owner}/{id}` returns up to 50 turns. A dashboard credential cannot send messages, synthesize speech, publish status, or retrieve firmware.

## Switchyard Notes

With Notes enabled, hold the screen and ask:

* “Please make a note on Switchyard capturing the idea of a solar-powered weather station.”
* “Create a Switchyard note called LILAC saying check the boot log.”
* “Append to the Switchyard note LILAC saying try a cold start.”

Use “saying” to separate the title from the text. Check what the device heard, then tap **Confirm** on the last preview page or **Cancel**. Anyone holding the unlocked device can do this—the tap confirms intent, and the bearer token identifies the client; neither identifies the speaker.

The same flow works over REST, the CLI, and MCP. A proposal does not write anything. Use the exact returned `action_id` within 60 seconds after reviewing `action_preview`. The next proposal from that client invalidates the previous one. Cancelling, expiry, a restart, or a consumed ID prevents later confirmation. HTTP 200 reports a decision—check `state` for the outcome; only `saved` means Switchyard acknowledged the expected content. If the connection drops during a write, inspect Switchyard before asking again; the server never replays the write.

```sh
familiar ask 'Make a Switchyard note called Orchard saying Check the apple trees'
familiar confirm "$ACTION_ID"  # or familiar cancel "$ACTION_ID"
```

The server recognizes explicit English commands before chat and search. With conversational routing off, a recognized proposal stays local to Familiar and its configured speech providers. Conversation history holds placeholders and a retry fingerprint if a key was supplied; the private action is excluded from model context. Unrecognized speech can still be treated as ordinary chat—keep passwords and sensitive dictation out of the assistant. The full preview must fit in 420 UTF-8 bytes. Append uses a unique exact note title or ID and checks the original revision; conflicts require a fresh review.

See [deploy/README.md](../deploy/README.md#switchyard-notes) for access and setup.

## Pictures

Say **“Draw me a fox reading a book”** or **“Generate an image of a treehouse at sunset.”** Review the subject and confirm to start drawing. On a [CoreS3](../firmware/cores3/README.md#pictures), tap the landscape icon to check the newest request. Use the dashboard's **Gallery** tab to see earlier pictures and download full-size PNGs.

Set `FAMILIAR_IMAGE_URL` (or `serve --image-url`) to the trusted endpoint of an existing sd-server, ending in `/sdapi/v1/txt2img`. Omit the setting to disable new drawings. Familiar sends only the subject of an explicit request to this endpoint, without conversation history, credentials, or audio. The provider can still log the subject—use a private connection and check its retention policy. This integration has no content filter.

The owner can draw by default when configured. Add `images` to a speaker's `chat` scopes to let it draw and retrieve its own results. To show those pictures on a dashboard, set `"images_for":["cores3"]` on the dashboard identity (default empty list; independent of `history_for`). The user request and acknowledgement are saved as an exchange, so history readers can see the prompt; gallery readers see pictures, device IDs, timestamps, and states.

```sh
familiar draw 'A fox reading a book under a pine tree' --request-id fox-1
familiar images
familiar image "$IMAGE_ID"
familiar image "$IMAGE_ID" -o fox.png
```

A drawing uses a fixed 512 × 512, eight-step Euler request with CFG 1 and the discrete scheduler. One worker serves up to three outstanding jobs (full queues return 429). Jobs progress from `queued` to `rendering` to `ready` or `failed`. The provider timeout is 150 seconds; restarting Familiar marks unfinished jobs failed. Retrying a committed request ID returns the original turn, even after failure or expiry—use a new key to request another picture. Stopping spoken playback does not cancel a submitted drawing.

SQLite holds the last 24 successful pictures per identity, re-encoded without provider metadata. Older cleared images return 404 while earlier request text, retry keys, and job records remain. Treat the database, backups, and downloaded files as private. Reducing gallery access requires editing the device registry and restarting the service.

## Web search

Ask “What are today's top news stories?” or “Search the web for the latest Rust release.” Search works through CoreS3, CLI, REST, and `familiar_ask` without changing device firmware.

Enable search on the daemon using your own endpoint with [SearXNG JSON output](https://docs.searxng.org/dev/search_api.html) enabled (requires a chat provider supporting JSON Schema structured responses):

```sh
export FAMILIAR_SEARXNG_URL=https://search.example/search
export FAMILIAR_TIMEZONE=America/New_York
```

The equivalent serve flags are `--searxng-url` and `--timezone` (defaults: search off, `UTC`). Check `search_configured` and `timezone` via `familiar status`.

Spoken greetings, simple story requests, and a few short explanation forms can skip search planning. General news briefings use the fixed query `world news`; for other questions the conversational model or isolated search planner decides between news, general search, or a direct answer using only the current question and local clock. Familiar sends a generated keyword query and filters to SearXNG, which may forward keywords to public search engines—keep sensitive information out of search questions, or say “don't search” to keep a specific question off the web.

A daily news request filters results within the past 24 hours; “this week” starts at local midnight on Monday; “the past week” covers seven rolling days. Older and undated results are removed before summarizing up to six distinct titles and snippets (linked pages are never fetched). Immediately after a sourced answer, ask “How do you know?” to hear the lookup time and up to three domains without running a new search. Follow-ups in the same conversation receive the latest sourced exchange's titles, publishers, and publication times so references like “the second story” work without another lookup. Run `familiar list` and `familiar history CONVERSATION_UUID` to inspect the full `sources` array.

## Project memory and continuity

The optional [personal workspace](awareness.md) adds read-only SIDE2 follow-ups, a rolling 30-day progress history, and longer-lived decisions and open issues. Its private preferences and activity records stay separate from reviewed project memories and SilverBullet.

A project can have one short memory and one handoff (up to 16 projects per linked group, 32 UTF-8 bytes per name, 320 bytes per entry):

* “Remember for project Orchid that the seedlings need water.”
* “Save a handoff for Orchid saying Check the new timer.”
* “List my saved projects.” / “Read the handoff for Orchid.” / “What do you remember about Orchid?”
* “Append the Orchid handoff to the Switchyard note Garden.”
* “Forget project Orchid.”

Each write shows a preview and requires confirmation; replacement checks the reviewed version. Exporting a handoff to Switchyard creates a new Switchyard review (requiring both `memory` and `notes`). Saved entries stay out of normal chat history and model prompts.

For optional continuity, set `"link_owner":true` on one trusted device identity in the private registry (requires `chat`, `agents`, and `memory`). The linked device and owner share the owner's projects and watch inbox, including dismissals, and can recall the pair's 12 latest text exchanges from the last 24 hours (excluding images and private actions) via `familiar recent`, `familiar_recent`, `GET /v1/recent`, “What were we talking about?”, or “Continue our last conversation.” Confirmations, action receipts, gallery permissions, and full histories remain separate.

### Recent chat between companions

For a phone and a household speaker, set `"recent_with":"speaker"` on the phone identity and `"recent_with":"phone"` on the speaker identity, using their actual IDs (both require `chat`), then restart. Each device reports `shared_recent` in status.

Either companion can ask “What were we talking about?” or “Continue our last conversation” across the 12-exchange, 24-hour window. This pairing grants no history listing, project access, watch access, or action approvals, and stays independent of `link_owner`. Follow-ups from a third identity, agent status, private actions, and image requests are excluded. For optional private phone access see the [tailnet listener](../deploy/tailnet/README.md).

## Shared SilverBullet memory

“Remember that I prefer tea in the morning” opens a private review; once confirmed, the fact is searchable immediately on the linked device and owner via “Search my memory for tea.” Lookups read matching excerpts directly to the caller without passing them into another model call, and hosted assistants never receive retrieved excerpts.

Prepare an operator-reviewed snapshot on the machine with SilverBullet:

```sh
umask 077
python3 tools/silverbullet_sync.py "$SPACE" --review "$PRIVATE/candidates.tsv"
# Review locally. Copy only column one of approved rows into approved.txt.
python3 tools/silverbullet_sync.py "$SPACE" --approved "$PRIVATE/approved.txt" \
  --output "$PRIVATE/library.json"
```

Keep all three files outside the space and repository; install only `library.json` in the private connectors directory. The exporter scans `Memory` and `Projects`, skips symlinks, and excludes new or edited excerpts until reviewed. Refresh the snapshot and restart to update.

For a locally synchronized space, add `--mounted-space /data/notes/space` (the absolute path inside the server) to prepare a dedicated `Memory/familiar-voice.md` page and its index entry. Startup and each confirmed save drain queued facts to that page using stable IDs; deleting a synced line forgets it.

## Silent daily briefing

Place `{"hour":8,"minute":0}` in `briefing.json` inside the private connectors directory, configure your IANA timezone, and restart with a live Side2 observer. At the configured local time, the owner's linked bell inbox receives one silent snapshot with connected host/agent counts and up to three agents waiting for input (or a stale notice if the observer is stale). No automatic audio, model call, prompt text, or terminal contents are involved. A restart within the hour catches up; the next briefing replaces yesterday's.

Say “Read my morning briefing” (or ask via CLI/MCP) to hear today's snapshot—or a fresh one if it hasn't run yet—without dismissing the notice.

## Local Generix Handbook

An optional read-only connector answers “Search the handbook for lilac-hostd” or “Handbook lilac-ctl pkg pull” (and `handbook_search` when conversational routing is enabled). Both routes require the `search` scope; explicit lookups run locally even when the chat provider or public search is offline.

Build the standalone server in the [Generix Handbook](https://github.com/cl-LILAC/generix-handbook) checkout with `make mcp`. Stage its trusted `build/lilac-handbook-mcp` beside the Familiar executable on the read-only release mount, and place a reviewed v2 `handbook.json` under the connectors directory (keep executables out of writable directories and verify both digests).

Each request spawns the fixed sibling with an empty environment, runs the stdio MCP handshake, and returns one user-level excerpt up to 320 characters within three seconds. Only private placeholders enter conversation history. To exercise locally:

```sh
python3 tests/handbook.py target/debug/familiar ../generix-handbook/build/lilac-handbook-mcp ../generix-handbook/build/handbook.json
```
