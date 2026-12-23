# Familiar

A personal assistant with a Rust daemon, a command line client and a stdio MCP
server. All three ship in one executable. The daemon owns the SQLite store and
talks to an OpenAI-compatible chat server. It supports Whisper, Kokoro, [pictures](#pictures) and
[web search through SearXNG](#web-search). Start a thread from the CLI and continue it from an MCP client or
another HTTPS client using the same identity.

The optional [personal workspace](docs/awareness.md) follows eligible agents
across the SIDE2 fleet and carries short references across trusted devices. Try “What’s everybody
working on?”, “Who needs me?” and “What was the question?” Review dated
reports and private preferences with `familiar awareness`. The workspace
is off until configured.

The optional [Phase A tool harness](docs/tool-harness.md) lets a trusted
local conversational model choose several SIDE2 reads, compare the results
and answer follow-ups. It requires a separate opt-in because the model
receives screened work evidence. Check the last attempts on the owner client
with `familiar awareness traces`.

The [CoreS3 companion](firmware/cores3/README.md) is a standalone Wi-Fi client.
Hold the touchscreen to speak, release to ask and tap once to stop a pending
response or interrupt playback. Tilt the board to see the companion react.
The display sleeps after 90 seconds at rest. Lift or tap to wake it.
Double-tap to [choose a companion](firmware/cores3/README.md#choose-a-companion),
preview its voice, adjust the volume or install a
[signed Wi-Fi update](firmware/cores3/README.md#firmware-updates).

[![Ready, hold to talk](firmware/cores3/docs/ready.png)](firmware/cores3/README.md)
[![Moss in Settings](firmware/cores3/docs/moss.png)](firmware/cores3/README.md#choose-a-companion)

## Choosing a chat model

Set `FAMILIAR_MODEL` on the server or the `model` parameter in Switchyard
to the exact alias reported by the provider at `/v1/models`. The default is
`qwen4-35b-a3b-avalon`. With `muse-glimmer-1.5-30b`, Familiar requests
low reasoning effort for both replies and search decisions and allows up to
256 tokens for the search decision. These options affect only Familiar's
requests. The choice of chat model leaves the speech workers unchanged.

After switching models, check `familiar status` and test a general question,
a spoken reply and a web lookup with source links. The readiness probe
checks database access. A local agent briefing can work even when the
chat provider is down.

## Conversational routing

To let a trusted chat model interpret natural speech, run the server with
`--conversational`, set `FAMILIAR_CONVERSATIONAL=true`, or use the Switchyard
`conversational=true` parameter. The default is off. Verify `conversational`
in `familiar status`. Use a provider that supports OpenAI-style automatic
function calling with `tool_calls` and a matching finish reason.

Try asking in your own words.

* “Is the Garden Fox agent still busy?” Follow up in the same thread with
  “Give me a heads up when it wraps up.”
* “Over in the sensors tab on lab, could we get Claude looking into why
  the display flickers after sleep?”
* “Jot this down in a new Switchyard note titled Garden. Try amber lenses.”

Familiar offers only the tools available to that caller. The default
conversational router can check Side2 and use the resulting labels in one follow-up tool call. A request
like “Check who's running and notify me when the Orchid agents finish”
produces one review for up to five matching rounds. Check the resolved
destinations and full text before confirming. Spoken Side2 writes,
watches, notes and drawings require review. A model cannot confirm.
Explicit API commands such as `POST /v1/watches` and `POST /v1/images`
still submit the requested operation directly.

For an incomplete launch, answer the location question in the same
conversation within a minute. To change an editable proposal, hold the
preview text on CoreS3 0.19 and say “Actually, use Codex and call him
Sherlock.” You can also use `familiar ask 'Call him Sherlock' -c THREAD
--revise-id ACTION` or send `conversation_id` and `revise_id` in a turn.
A revision consumes the old approval and merges only the supplied fields.
Review the replacement before confirming. If editing fails, start again.
Only the client that made the proposal can change or approve it.

Invalid or incomplete tool calls never run. The existing search planner
separately checks public lookups using only the current question.

**Default conversational privacy.** Enabling this sends the current utterance, including any
names and dictated text, and up to four recent exchanges to the configured
chat provider. A status follow-up can include prior user questions. The
router can receive a bounded list of agent labels and states. It omits
agent replies, raw snapshots, terminal contents, private draft
history, image jobs and connector credentials. User text can itself contain
secrets. Keep those out of speech and chat. Local project commands, explicit
well-formed notes, and some common status requests still bypass inference.
When the [private tool harness](docs/tool-harness.md#trust-and-disclosure)
is enabled, ordinary work questions go to the model for tool selection.
Its private rounds can include screened statements from agents.

**Voice timing.** On the live dialog socket, if neither a reply nor an
opening sentence is ready after 1.1 seconds from the voice command, Familiar
can play a short neutral acknowledgement. It caches that clip per voice in
memory and leaves it out of history. Fast answers skip it. The dashboard
plots the first answer audio, with separate timing for acknowledgements.
`first_audio_ms` remains the first PCM of either kind. `ack_ms` and
`answer_audio_ms` are null when the corresponding audio was never sent.
These timings run from the end of capture at the server. They exclude
speaker buffering on the device.

## Use the installed client

```sh
familiar status
familiar agents
familiar ask 'What notes are in C major seven?'
familiar ask -c CONVERSATION_UUID 'Transpose that chord up one whole step.'
familiar list
familiar history CONVERSATION_UUID
familiar speak 'Ready when you are.' --voice bf_emma -o greeting.wav
familiar transcribe greeting.wav
```

The optional `--voice` applies to one WAV. Run `familiar status` to see
`voice_choices`. For Kokoro, the five presets are Orbit (`af_heart`),
Moss (`bf_emma`), Ember (`am_puck`), Vesper (`bm_fable`) and Pip (`am_fenrir`).
The optional [speech bundle](speech/README.md) adds five Fast voices,
live captions and optional GPU transcription with Whisper Small English Q8.
Use `piper_lessac`, `piper_alba`, `piper_ryan`, `piper_alan` or `piper_joe`
when advertised. Omit the flag
to use the configured server default. The speech provider must support the
chosen voice.

The Linux client reads `FAMILIAR_URL` and `FAMILIAR_TOKEN_FILE`. For a
[self-signed server](deploy/README.md#self-signed-https), copy its public
certificate over an authenticated channel and point `FAMILIAR_CA_CERT` to it.
For example, if your server's certificate covers `assistant.example`, use

```sh
export FAMILIAR_URL=https://assistant.example:8787
export FAMILIAR_TOKEN_FILE="$HOME/.config/familiar/client.token"
export FAMILIAR_CA_CERT="$HOME/.config/familiar/server.pem"
familiar status
```

With `--ca-cert` or `FAMILIAR_CA_CERT`, the client requires HTTPS, uses that
certificate as its only trust anchor and checks the URL's hostname or IP.
This setting affects only the Familiar CLI and MCP client. The daemon's
connections to model, search and audio providers use the schemes in their own URLs.

Keep Familiar private and use HTTPS across the network. Protect each bearer token as a credential. Plain HTTP exposes tokens, text and audio
to anyone able to observe the connection. Prompts and answers persist in SQLite.
The daemon processes audio in memory. Providers may have their own logging policies.

## Web dashboard

Open the server's HTTPS root in a browser and sign in with a dedicated
read-only dashboard token. No extra port, frontend build or external
assets are required. Verify the certificate before entering a token.
Local development on loopback can use HTTP. Never put a token in a URL.
The page keeps it in memory and clears the view on sign-out or reload.
Only the static sign-in shell and its assets are public.

Create the token with `familiar init --token-file dashboard.token`.
Add an entry to the [private registry](#device-access) and restart
Familiar. The token below is a placeholder. Substitute the file contents
privately, keeping the registry outside source control.

```json
{
  "token": "<private dashboard token>",
  "identity": {"id": "desk", "scopes": ["dashboard"], "history_for": []}
}
```

* **Overview** shows database readiness, configured providers, request
  timestamps for chat clients, and recent voice latency. A client's last
  request can be a background check. A sleeping device may be silent.
  Loading the page never runs inference or probes upstream services.
* **Activity** keeps the last 100 text, speech and completed recording
  requests in RAM. Each entry includes the client ID, operation, outcome
  and server timings. No prompts, replies, audio, tokens or raw logs are
  captured here. Restarting the server clears this list. Voice timings
  start after capture and exclude device playback. Synthesis covers answer clips
  and can overlap with generation. An acknowledgement is timed separately.
* **Agents** shows the current read-only Side2 snapshot. Filters include
  host, project, task and requests for input. Stale snapshots expire.
* **Gallery** appears when the token has an `images_for` grant. Open
  a completed picture to save a PNG. Pictures are fetched on this tab
  only. Leaving the gallery releases the in-memory image URLs.
* **Conversations** is opt-in. Set `history_for` to the specific chat
  identities whose saved exchanges this credential may read, for example
  `["owner","cores3"]` if both are desired. This includes Side2 answers
  and search sources. The default empty list hides this view. Granting
  access does not change the original clients' permissions.

The active page refreshes every ten seconds. `GET /v1/dashboard` returns
the overview, Side2 feed and activity. Run `familiar dashboard` with the
dashboard token for the same JSON. `GET /v1/dashboard/conversations`
lists the latest 50 permitted threads with last-question previews.
`GET /v1/dashboard/conversations/{owner}/{id}` returns up to 50 turns.
A dashboard credential cannot send messages, synthesize speech, publish
status or retrieve firmware. Use a separate token for other clients.

## Switchyard Notes

With Notes enabled, hold the screen and ask one of the following.

* “Please make a note on Switchyard capturing the idea of a solar-powered weather station.”
* “Create a Switchyard note called LILAC saying check the boot log.”
* “Append to the Switchyard note LILAC saying try a cold start.”

Use “saying” to separate the title from the text. Check what the device
heard, then tap **Confirm** on the last preview page or **Cancel**.
Anyone holding the unlocked device can do this. The tap confirms intent,
and the bearer token identifies the client. Neither identifies the speaker.

The same flow works over REST, the CLI and MCP. A proposal does not write
anything. Use the exact returned `action_id` within 60 seconds, after
reviewing `action_preview`. The next proposal from that client invalidates
the previous one. Cancelling, expiry, a restart or a consumed ID prevents
later confirmation. HTTP 200 reports a decision, check `state` for the
outcome. Only `saved` means Switchyard acknowledged the expected content.
If the connection drops during a write, inspect Switchyard before asking
again. The server never replays the write.

```sh
familiar ask 'Make a Switchyard note called Orchard saying Check the apple trees'
familiar confirm "$ACTION_ID"  # or familiar cancel "$ACTION_ID"
```

The server recognizes explicit English commands before chat and search.
With conversational routing off, a recognized proposal stays local to
Familiar and its configured speech providers. Conversation history holds
placeholders and a retry fingerprint
if a key was supplied. The private action is excluded from model context.
Unrecognized speech can still be treated as ordinary chat. Keep passwords
and sensitive dictation out of the assistant. The full preview must fit
in 420 UTF-8 bytes. Append uses a unique exact note title or ID and checks
the original revision. Conflicts require a fresh review.

See [deployment](deploy/README.md#switchyard-notes) for access and setup.

## Pictures

Say **“Draw me a fox reading a book”** or **“Generate an image of a
treehouse at sunset.”** Review the subject and confirm to start drawing.
On a [CoreS3](firmware/cores3/README.md#pictures), tap the landscape icon
to check the newest request. Use the dashboard's **Gallery** tab to see
earlier pictures and download full-size PNGs.

Set `FAMILIAR_IMAGE_URL` (or `serve --image-url`) to the trusted endpoint
of an existing sd-server, ending in `/sdapi/v1/txt2img`. Omit the setting
to disable new drawings. Familiar sends the subject of an explicit request
to this endpoint, without the conversation, credentials or audio. The
provider can still log the subject. Use a private connection and check its
logging and retention settings. This integration has no content filter.

The owner can draw by default when configured. Add `images` to a speaker's
`chat` scopes to let it draw and retrieve its own results. To show those
pictures on a dashboard, set `"images_for":["cores3"]` on the dashboard
identity, matching the speaker ID. The default is an empty list.
Gallery access is independent of `history_for`. The user request and
acknowledgement are saved as an exchange, so history readers can see the
prompt. Gallery readers see pictures, device IDs, timestamps and states.

```sh
familiar draw 'A fox reading a book under a pine tree' --request-id fox-1
familiar images
familiar image "$IMAGE_ID"
familiar image "$IMAGE_ID" -o fox.png
```

Use the returned `image_id` for `IMAGE_ID`. A drawing uses a fixed
512 × 512, eight-step Euler request with CFG 1 and the discrete scheduler.
One worker serves up to three outstanding jobs. Full queues return 429.
Jobs progress from `queued` to `rendering` to `ready` or `failed`. The
provider timeout is 150 seconds. Restarting Familiar marks unfinished
jobs failed. Retrying a committed request ID returns the original turn,
even after failure or expiry. Use a new key to request another picture.
Stopping spoken playback does not cancel a submitted drawing.

SQLite holds the last 24 successful pictures per identity, re-encoded
without provider metadata. Older cleared images return 404. Earlier
request text, retry keys and job records remain. Treat the database,
its backups and downloaded files as private. Reducing gallery access
requires editing the device registry and restarting the service.

## Connect an MCP client

Configure a stdio server with the binary's absolute path and the argument
`mcp`. A launcher script can supply the environment variables above.

```toml
[mcp_servers.familiar]
command = "/absolute/path/to/familiar"
args = ["mcp"]
```

With a standalone executable, set the same variables in the MCP process
environment. The SDK handles the handshake. Standard output is
reserved for protocol messages. Starting an MCP server does not start another
daemon or open another port.

| Tool | Arguments | Effect |
| --- | --- | --- |
| `familiar_status` | none | Reports the version, model, timezone and configured search and audio providers |
| `familiar_dashboard` | none | Reads dashboard status and timing data with a dashboard token |
| `familiar_confirm` | `action_id` | Apply a reviewed proposal after explicit user approval |
| `familiar_cancel` | `action_id` | Discard one's own proposal |
| `familiar_draw` | `prompt`, optional `request_id` | Queues an explicit drawing request and saves the exchange |
| `familiar_images` | none | Lists permitted picture jobs without prompts |
| `familiar_image` | `image_id` | Returns an MCP image block when ready, otherwise job metadata |
| `familiar_sessions` | none | Reads fresh Side2 session labels and states |
| `familiar_agents` | none | Reads current agent states, attention flags and a short briefing |
| `familiar_conversations` | none | Lists up to 50 recent threads with counts and Unix timestamps |
| `familiar_history` | `conversation_id` | Reads the last 50 exchanges in chronological order |
| `familiar_ask` | `text`, optional `conversation_id`, `request_id` | Sends a prompt and saves a complete exchange |

Treat model output and source metadata as untrusted content. Familiar can use
one read-only search per question when enabled. It cannot run shell commands.
Model context is limited to the most recent eight complete
exchanges in the selected conversation. Audio clients can upload a complete WAV
or use [live listening](#live-listening).

## Build and test on Linux

Use the locked dependencies, Rust edition 2024, a C compiler for SQLite, Python
3 and the OpenSSL 3 CLI for integration tests. The release was built in a Rust bookworm
container for x86-64 Linux. Use a bookworm-compatible build for the Debian
runtime image. Follow the machine's build budget when scheduling these commands.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -j 4 -- -D warnings
cargo test --locked -j 4 -- --test-threads=1
cargo build --locked --release -j 4
python3 tests/smoke.py target/release/familiar
python3 tests/dispatch.py target/release/familiar
python3 tests/conversation.py target/release/familiar
python3 tests/replies.py target/release/familiar
python3 tests/continuity.py target/release/familiar
python3 tests/awareness.py target/release/familiar
python3 tests/awareness_fleet.py target/release/familiar
python3 tests/harness.py target/release/familiar
```

For optional browser checks, install Playwright for Python and Chromium,
then run `python3 tests/dashboard.py target/release/familiar`. Set `CHROME`
to an executable path to use a system browser. Only synthetic data is used.

The smoke test runs over loopback HTTP and HTTPS with a temporary token,
disposable certificate and local provider fixture. It checks certificate and
hostname validation, downgrade rejection, authentication, request limits,
failure handling, retry keys, all MCP tools, shared conversation state,
speech I/O and a cold restore. It does not contact the real providers.

## Run a private development instance

```sh
bin=$PWD/target/release/familiar
export FAMILIAR_TOKEN_FILE=$PWD/data/familiar.token
export FAMILIAR_URL=http://127.0.0.1:8787
"$bin" init
"$bin" serve --llm http://127.0.0.1:18190/v1 \
  --stt http://127.0.0.1:8881/v1 --tts http://127.0.0.1:8880/v1
```

Run `init` once. It creates a mode-0600 token without printing it, refusing to
overwrite any file. By default the server uses `data/familiar.db`, listens only
on loopback, and requires a token file. Keep the database directory private.
Omit either speech provider to disable that path. Set `FAMILIAR_MODEL` to override
`qwen4-35b-a3b-avalon` or `FAMILIAR_VOICE` to override `af_heart`.
See `familiar serve --help` for flags.

## Device access

The original token keeps its existing conversations, search and speech
access. It can also read agent status. To grant a shared speaker its own
identity, set `FAMILIAR_DEVICES_FILE` or pass `serve --devices-file PATH`.
This optional file is read once at startup. Changes require a restart.

For example, create two independent random tokens and a private registry
outside the repository. The last command refuses to overwrite an existing
registry. On separate machines, transfer only the required files privately.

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

Keep `devices.json` mode 0600 on the server, away from arguments, logs,
source control and deployment manifests. Use stable, unique IDs of 1–48
ASCII letters, digits, underscores or hyphens. The ID `owner` is reserved.
Rotating a token with the same ID preserves that history. Reusing an ID
for a different device would give it that identity's context.

| Scope | Access |
| --- | --- |
| `chat` | Own turns and follow-ups, audio, voice sockets and signed firmware |
| `search` | Public web lookup and the configured local Generix Handbook, requires `chat` |
| `memory` | Read and review saved projects and configured shared memories. Requires `chat` |
| `awareness` | Share the [personal SIDE2 workspace](docs/awareness.md), read open questions and manage its private digest, thread notices and preferences. Requires `chat` and the connector |
| `assistants` | Explicitly route to persistent hosted Side2 sessions. Requires `chat` and `link_owner` |
| `questions` | Read Side2 choices and confirm answers. Requires `chat` and `link_owner` |
| `dispatch` | Request, approve and reconcile scoped Side2 actions. Requires `chat` |
| `workspace` | Review and create Side2 spaces, tabs and named agents on configured hosts. Requires `dispatch` |
| `notes` | Propose and confirm Switchyard note creation and append. Requires `chat` |
| `images` | Draw, fetch own results by ID and preview the newest. Requires `chat`. Listing also requires `history` |
| `history` | List and read this identity's stored conversations |
| `agents` | Read the shared status view and ask about it in chat |
| `dashboard` | Read-only service diagnostics, agent feed and explicitly granted histories or galleries. Use alone |
| `publish` | Replace the status snapshot only, incompatible with every other scope |

Each identity has its own conversation IDs and retry keys. The speaker
example can continue its own conversations without listing or downloading
history. Server administrators can still read the SQLite database.

## Agent status

Use `familiar agents`, the `familiar_agents` MCP tool or `GET /v1/agents`.
Check `fresh` before reporting activity. Ask “Does anyone need my input?”,
“How are my agents doing?” or “How is the Orchid agent doing?”
Try “Does it need input?” or “Which host is it on?” as follow-ups.
A question like “Which agents have been working recently?” switches
back to the connected fleet. “Which projects can you see?” lists project
names. Follow-ups use up to eight consecutive status questions from the
same conversation. An unrelated chat turn ends that context.

With conversational routing off, recognized questions use local word and
label matching. They do not invoke
a model or web search. A partial match is identified as such. Other phrasing
can go to normal chat, so use the dedicated endpoint for sensitive queries.
Status exchanges stay in their conversation. Only [conversational routing](#conversational-routing)
can reuse the user question in a later model request. Reading the endpoint and tapping the envelope
create no turns. The status endpoints have no agent controls.

The [Side2 daemon](https://github.com/esko997/side2) can send its built-in
read-only activity view directly to Familiar. Configure the daemon with
`SIDE2_ACTIVITY=1`, `SIDE2_ACTIVITY_URL` set to the full HTTPS
`/v1/agents` endpoint, `SIDE2_ACTIVITY_TOKEN_FILE` pointing to the
publish-only token and `SIDE2_ACTIVITY_CA_FILE` pointing to the trusted
PEM. Use the daemon that already sees the desired personal workspaces and
peers. Everyone with the agents scope sees the same labels. Keep sensitive
material out of workspace, tab and pane names.

The daemon sends one complete snapshot every ten seconds by authenticated
`PUT /v1/agents`. A successful replacement returns 204. Only the last
snapshot is served, and only for 30 seconds. The service starts empty.
An unavailable feed cannot establish that no one needs attention.
An offline peer contributes to the offline count only.

For recent work, Familiar keeps a last-seen-working time in RAM for each
connected host, project and tab label. The maximum window is 30 minutes.
The service needs to have seen the agent working. An idle tab at startup
does not establish prior work. Observations disappear on restart, a feed
gap of 30 seconds, or removal of the matching label. A renamed or duplicated
tab can limit continuity. Work that starts and finishes between snapshots
can be missed. This view cannot establish who made a change, why a task
stopped, or what was said in an agent conversation.

When the snapshot is fresh, the JSON response includes
`recent.window_seconds`, `recent.observed_seconds` and `recent.agents`.
Each recent entry contains `host`, `project`, `task` and
`last_working_seconds_ago`. Use the main `agents` array for current state.
A recent observation alone never triggers the envelope.

```json
{
  "hosts": ["desktop"],
  "offline": 1,
  "agents": [
    {"host": "desktop", "project": "Orchid", "task": "build", "state": "blocked", "needs_input": true}
  ]
}
```

States are `working`, `idle`, `blocked` or `unknown`. The input flag
reflects a pending prompt or a blocked agent. Each snapshot supports up to
64 unique hosts and 256 agents. The service rejects unknown fields.
`GET /v1/agents/attention` returns `pending`, `clear` or `unavailable` as
plain text. `GET /v1/agents/briefing` returns just the JSON briefing.


### Named Side2 sessions

Ask “What's going on with the agent shell pocket-dev?” or use
`familiar sessions`, `familiar_sessions` or `GET /v1/agents/sessions`.
The optional direct observer adds shell names, tabs and harnesses to the
aggregate view. Requests require the `agents` scope. A duplicate name
needs a host, project or tab to disambiguate it.

In the private connectors directory, place these three files.

* `observer.json` containing
  `{"url":"wss://hub.example:8786/v2","host":"desktop"}`. Use the exact
  Side2 hub peer ID and a URL covered by its certificate.
* `observer-ca.pem` containing the hub's trusted CA.
* `observer.token` containing a dedicated token with file mode 0600.
  For the original v2 protocol grant `workspace:read` and `term:meta`.
  Add `fleet:read` and `fleet:route` for connected peers. The legacy
  metadata grant also allows clearing flags in Side2. The observer only
  sends `fleet.status`, `workspace.get` and `terminal.list`.

The observer refreshes every six seconds. It drops disconnected or stale
views after at most 18 seconds. Only display fields are returned. Neither
terminal text nor internal session identifiers go to the model or clients.
The independent activity feed still provides recent work and attention.

### Hosted assistants via Side2

“Ask Claude, why is the ocean blue?” routes only that question. “Talk to
Codex” keeps the same backend for this client and thread until you switch back.
“Back to Familiar” switches back. Antigravity also accepts “agy”. These
explicit requests skip local chat inference. Recognition and playback stay
on Familiar. An assistant has its own persistent context across all users
of its dedicated Side2 session, even after the voice thread ends.

Use separate, restricted, interactive sessions. Review the provider's
permissions and retention policy before enabling this on a shared device.
Familiar doesn't forward local history, retrieved memories or credentials.
The provider and the remote terminal do receive the question. Both prompt
and answer are private placeholders in Familiar. If disconnected, check
Side2 before trying again. Stopping playback doesn't stop a remote agent.

In the private connectors folder install `assistants-ca.pem`, a mode 0600
`assistants.token` and `assistants.json` for a direct Side2 host. Grant only
`agent:observe`, `agent:message:granted` and `transcript:read` for the exact
sessions. Populate the pins from an authenticated `agent.snapshot`.

```json
{"url":"wss://lab.example:8786/v2","host":"lab","epoch":"80","space_id":"5",
 "sessions":{"codex":{"session_id":"14","session_ref":"80.2","tab_id":"9"}}}
```

Each key is one of `codex`, `claude` and `agy`. A daemon restart or a replaced
session requires an operator to recheck the destination and update the pins.
Add `assistants` to the linked speaker's scopes to opt it in. The owner
uses the connector automatically. Check `assistants` on `GET /v1/status`.
The CLI, MCP `familiar_ask` and the turns API use the same routing.

### Reading agent replies

With conversational routing, the agent observer and the optional reply
connector enabled, ask “What did garden-dev say?” or ask about its
status and then “What did it conclude?” Follow up with “Read the whole
reply verbatim.” A named status answer selects that exact Side2 session
for up to ten minutes on that identity and conversation. For example,
“image one” and “image 1” can select `image1`. Ambiguous names, missed
lookups and fleet summaries clear the selection. A follow-up then needs
a name. Spoken summaries start with the agent’s name. A new prompt or
a change of session can prevent a read. Idle alone
doesn't establish that an agent finished successfully.

Familiar checks a fresh direct snapshot before and after reading the
transcript tail. It accepts only a complete assistant entry from an idle
session. It sends just that entry to the trusted model for a short summary,
in a separate request without tools. In verbatim mode the original Markdown
goes straight to the caller and speech synthesizer. Speech engines can
pronounce punctuation, numbers and code differently from their spelling.
The limit is 32 KiB of UTF-8. History and retry responses contain only a
private placeholder. The normal voice acknowledgement can play first.

To opt in, add `replies.json` to the private connector directory. Map each
observer host label to the peer ID advertised by its **direct** WSS daemon.

```json
{"lab":{"url":"wss://lab.example.org:8786/v2","peer_id":"lab-node"}}
```

For this example, install `reply-lab-ca.pem` and an owner-only
`reply-lab.token` issued on the target with `agent:observe,transcript:read`
and restricted to host `lab-node`. Restart Familiar. No fleet routing,
terminal or write grant is needed for this credential. Keep the token
server-side. Its underlying read grant covers entire transcripts. Access
through Familiar is limited to the owner and linked speaker with agent
access. Anyone using that speaker can hear the contents of an assistant
reply, including any sensitive material the agent itself included.

### Agent watches

“Please let me know when the pocket-dev agent is done with its current
round” previews a one-shot watch. Confirm to register it. Try “Show my watches” to check for
notices. On CoreS3 0.14 or newer a quiet bell appears on the normal
attention poll while awake. Tap to read the oldest notification. Close
keeps the notification and Acknowledge dismisses just that notice.
The envelope continues to indicate pending input in Side2.

| CLI | MCP | REST |
| --- | --- | --- |
| `watch pocket-dev` | `familiar_watch` | `POST /v1/watches` with `{"target":"pocket-dev"}` |
| `watches` | `familiar_watches` | `GET /v1/watches` or peek at `GET /v1/watches/next` |
| `ack ID` | `familiar_ack` | `POST /v1/watches/{id}/ack` with `{}` |
| `unwatch ID` | `familiar_unwatch` | `POST /v1/watches/{id}/cancel` with `{}` |

Watches require the direct observer and the `agents` scope. The direct API
selects one unambiguous running session. Voice group approvals recheck
every displayed session and register all of them in a single transaction. The watch
follows the peer, daemon and session through a restart of Familiar.
A blocked or exited state or at least six seconds of observed idle ends
the watch. A connection loss alone never ends it. Brief transitions can
be missed. A different daemon identity interrupts tracking. A prompt on
screen may mean idle even if background work continues. Only the agent
can establish whether the task succeeded.

Each identity has its own inbox with at most 24 watches and notices in
total. Watches expire after seven days and notifications after 30 days.
`GET /v1/agents/attention` also supports `watch` and `watch+pending`.
No Side2 input or attention flags are changed.

### Optional Side2 agent API

Enable the narrower protocol by setting `"use_agent_api":true` and a
`peers` map in `observer.json` and replacing its token with one granting
`agent:observe` and, for peers, `fleet:route`. Alternatively, omit `peers` and set
`"discover_peers":true` to refresh the connected, supported host list every
90 seconds from the authenticated welcome. The observer uses
`agent.snapshot` and `agent.watch` on the configured hub and peers. It
does not fall back to legacy reads. A reset or change of session or round
interrupts the corresponding watch. Where Side2 reports a round outcome,
Familiar distinguishes completion, failure and cancellation. The value
`ended` means the result is unknown. Short-lived states can be missed.

Dispatch is off by default and requires Side2's `agent.v1` capability.
Keep these private credentials on the server. Each connector uses a
separate JSON file, a mode 0600 token and a trusted PEM CA, as above.

* `dispatch.json`, `dispatch.token`, `dispatch-ca.pem` for launches and
  messages to agents owned by that credential. Grant `agent:observe`,
  `agent:launch`, `agent:message:owned` and optionally `fleet:route`.
  Configure approved launch profiles and spaces on the destination daemon.
* `existing.json`, `existing.token`, `existing-ca.pem` for named existing
  agents. Grant `agent:observe`, `agent:message:granted` and optionally
  `fleet:route`, restricted to explicitly approved sessions. Only the
  phrase “existing agent” selects this connector.

Example dispatch configuration with one optional host alias and defaults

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

For a fixed destination add `"restrict":{"space_id":"3","tab_id":"8"}` to
the matching defaults entry. A restricted launch requires the configured
profile, exact labels and IDs. For existing agents, include `session_id`
as a decimal string and `name` in the same restriction. Apply corresponding
grants in Side2 and omit routes you do not need.

Try “Start a new agent shell under the Orchid Tools tab on lab,
investigating the build”, “Dispatch an agent on lab to check the build”,
“Message agent session 42 on lab saying Please run the tests”, or
“Message existing agent garden-dev saying Please check the build”.
You can also say “Create a new agent on lab to check the build” or
“Spin up an agent in the Tools tab on lab.” Without a named host,
requests target only the configured hub. Side2 launches a configured
profile in an existing tab. Creating a space, tab or named agent
requires the separate [workspace connector](#side2-workspace-creation).

Spoken requests can use a host alias, a unique tab title or a space and
tab together. Familiar checks for a direct match first, then tries spoken
numbers and initials such as “E S P thirty-two L E D matrix.” A close match
for a host, space, tab, profile or agent name shows what Familiar heard and
the resolved destination. Check the preview before confirming. Similar
scores require a more specific request. Numeric session IDs stay exact.
Matching leaves the task and message text unchanged. The server checks
the same destination, session identity and grants again at confirmation.

Use the same review and confirm flow as Notes. Confirming a launch with
a task authorizes one message to that exact new session if it becomes ready within a short check.
If only the launch succeeds, send a separate message when ready.
`submitted` reports local submission only. With an uncertain result check
`familiar receipt ID`, `familiar_receipt` or `GET /v1/actions/{id}/receipt`
before taking further action. Receipt lookup never submits the task again.
Familiar stores request IDs and delivery status without storing task text.
An agent runs with the local capabilities of its configured profile.
Enable `dispatch` only on clients you trust to initiate that work.

## Side2 workspace creation

One preview covers the entire request. Try these with the workspace connector enabled.

* “Create a new space called Hardware Experiments on lab with a tab called LED Matrix and a Codex agent named Scout. Have it investigate display drivers.”
* “Create a tab called Sensors in Orchid on lab with a Claude agent named Grove to check the build.”
* “Launch an agy agent named Scope under the Orchid Sensors tab on lab.”
* “Create a space called Greenhouse on lab.”

Use “called” or “named” for new names. “To” and “have it” introduce the
initial task. Existing destinations can use spoken or close matches. New
labels are literal. Familiar rejects duplicate space or tab names within
the same parent. The review lists what will be created and what already
exists. Read it completely before confirming. Launches can spend quota
and act with the local user's permissions.

Place a private `workspace.json` and mode 0600 `workspace.token` alongside
the dispatch connector. Familiar reuses its WSS endpoint and pinned CA.
A minimal example for one target follows.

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

Use exact peer IDs, existing absolute directories and verified executables.
Omit unavailable harnesses. Restrict the separate Side2 token to the listed
hosts. Grant `agent:observe`, `workspace:write`, `term:lifecycle` and
`fleet:route` for remote peers. The workspace token is powerful. Side2
also permits deletion and arbitrary terminal creation with these grants.
Familiar exposes only creation and the naming of a just-launched agent.
It never accepts a command string, executable, flags or directory from
a spoken request. Keep the credential server-side. Grant the new
`workspace` scope only to trusted devices. The original owner is enabled
when the connector is configured.

When a request omits a harness, Familiar uses Codex. On the hub, Codex
in the restricted dispatch space uses its configured profile and can send
the initial task once the new session is ready. Other workspace launches
use the configured executable and directory. These launches do not gain
`agent:message:owned` access. An initial task goes in one command-line
argument, visible to local process inspection. For an existing tab,
Side2 also saves those arguments in the tab settings. Keep secrets out of
the request. A new agent may wait for sign-in or a trust prompt.

A host without a configured destination uses the space “Familiar” and a
new tab when no tab was specified. The preview shows any generated names.
An explicit “new space, tab and shell” uses “Familiar” and “Tasks” and
requires a different name if that space already exists.

The server rechecks the plan before the first write. Side2 workspace
operations are separate calls. A later failure can leave a new space, an
empty tab or a running terminal without a tab. Familiar records completed
steps and IDs in `workspace_receipts`, without the prompt or agent name.
Check `familiar receipt ID` or `familiar_receipt` for `partial` or
`uncertain` outcomes. Inspect Side2 before issuing another request.
Familiar never repeats an uncertain write or deletes partial work.
A launch receipt does not prove the task ran.

For an optional integration test, use a local Side2 checkout with its
`agent_pty_fixture` test target built. This runs two isolated daemons and
inert harnesses over loopback.

```sh
python3 tests/workspace_side2.py target/release/familiar "$SIDE2_SRC" "$SIDE2_BINARY" "$SIDE2_BUILD/agent_pty_fixture"
```

## Project memory and continuity

The optional [personal workspace](docs/awareness.md) adds read-only SIDE2
follow-ups, a rolling 30-day progress history and longer-lived decisions
and open issues. Its private preferences and activity records stay separate
from reviewed project memories and SilverBullet. Each trusted companion
uses a separate credential.

A project can have one short memory and one handoff. Each linked group
can have 16 projects. Use up to 32 UTF-8 bytes for the project name and
320 for each entry. Read them back by name.

* “Remember for project Orchid that the seedlings need water.”
* “Save a handoff for Orchid saying Check the new timer.”
* “List my saved projects.” “Read the handoff for Orchid.”
* “What do you remember about Orchid?”
* “Append the Orchid handoff to the Switchyard note Garden.”
* “Forget project Orchid.”

Each write shows a preview and needs confirmation. Replacement checks the
version that was reviewed. The append flow copies the handoff into a new
Switchyard review, requiring both `memory` and `notes`. The text stays out
of normal chat history and model prompts. Saved entries live in the server
database until replaced or forgotten. Deleting an entry leaves any note
already exported to Switchyard intact.

For optional continuity set `"link_owner":true` on one trusted device's
identity in the private registry. That identity requires `chat`, `agents`
and `memory`. The linked device and owner share the owner's projects and
watch inbox, including dismissals. While linked, any previous independent
notebook and watch inbox on the device are hidden. Confirmations, action
receipts, gallery permissions and full histories remain separate.

Anyone using the linked speaker can recall the pair's 12 latest text
exchanges from the last 24 hours, including agent updates. Images and
private actions are excluded. Use `familiar recent`, `familiar_recent` or
`GET /v1/recent` for the newest exchanges first. Try “What were we talking
about?” for a reminder. “Continue our last conversation” prefers the
other device's latest chat. Ask the follow-up in the returned conversation.
Familiar looks up at most six earlier exchanges from that thread for the
next few turns. Only exchanges still shared at each request can be reused.
Removing the link and restarting disables that lookup. Replies already
saved to a client's own conversation remain there.

### Recent chat between companions

For a phone and a household speaker, set `"recent_with":"speaker"` on
the phone identity and `"recent_with":"phone"` on the speaker identity,
using their actual IDs. Both must have `chat`. Restart after editing the
private registry. Each device reports `shared_recent` in its status.
Removing either grant or identity and restarting turns off the link.

Anyone who uses either companion can ask “What were we talking about?”
or “Continue our last conversation.” A handoff prefers the newest eligible
chat from another linked identity in the 12-exchange, 24-hour window.
This pairing grants no history listing, project access, watch access or
action approvals. The original owner link stays independent. Follow-ups
from a handoff with a third identity, agent status, private actions and
image requests are excluded from companion recall. Revocation stops
future lookups, but cannot unsay a reply already delivered.

For optional private phone access see the [tailnet listener](deploy/tailnet/README.md).

## Web search

Ask “What are today's top news stories?” or “Search the web for the latest
Rust release.” Search works through the CoreS3, CLI, REST and
`familiar_ask` without changing the device firmware.

To enable it, set these variables **on the daemon** and restart it. Use your
own endpoint with [SearXNG JSON output](https://docs.searxng.org/dev/search_api.html)
enabled. The chat provider must support JSON Schema structured responses.

```sh
export FAMILIAR_SEARXNG_URL=https://search.example/search
export FAMILIAR_TIMEZONE=America/New_York
```

The equivalent serve options are `--searxng-url` and `--timezone`. The defaults
are search off and UTC. Run `familiar status` to check `search_configured`
and `timezone`. The status flag indicates configuration only.

Spoken greetings, simple story requests and a few short explanation forms
can skip search planning. For common general briefings such as “What are
the top news stories this week?” a search-enabled client uses the fixed
query `world news`. For other questions the conversational model can ask
for a lookup when facts change or it is unsure about a public topic.
The isolated search planner uses the current question and local
clock to choose news, general search or a direct answer. That decision
does not receive previous messages. Familiar sends a generated keyword query
and filters to the configured endpoint. SearXNG may forward keywords to public
search engines. Keep sensitive information out of search questions. Say
“don't search” to keep a specific question off the web. Omit the search URL
to disable all web lookups.

A daily news request filters for results with a reported age or timestamp
within the past 24 hours. “This week” starts at local midnight on Monday.
“The past week” covers seven rolling days. SearXNG supplies a month of
candidates for weekly requests. Familiar removes older and undated results
before summarizing. Availability depends on the engines. Familiar uses
up to six distinct results and summarizes titles and snippets. It does not
visit the linked pages. If search fails or finds nothing suitable, it tells
you. The answer can still contain mistakes.

Immediately after a sourced answer, ask “How do you know?” to hear the
time of that lookup and up to three result domains from the same conversation.
This explanation does not run a new search.

Follow-ups stay in the same conversation. The answering model receives the
latest sourced exchange’s titles, publishers and publication times within
the recent history. It can interpret “the second story” without another
lookup. To request a fresh search, name the topic in your question. Earlier
messages and their sources stay out of the keyword selection step.

For the evidence behind a briefing, run `familiar list`, then
`familiar history CONVERSATION_UUID`. The `sources` array lists the results
provided to the model. Each has a title, URL, publisher and, when available,
a UTC publication time. Relative ages yield approximate timestamps. The
array can include stories omitted from a short spoken reply. Snippets and
search plans are transient. Retrying an already saved request returns its
original answer and sources.

## HTTP contract

Use `Authorization: Bearer <token>` for every `/v1` route. The unauthenticated
`GET /health` reports liveness and `GET /ready` verifies database access.
Neither probe performs inference. `GET /v1/status` reports configuration.

```http
POST /v1/turns
Content-Type: application/json
Authorization: Bearer <token>

{"text":"Give me a dreamy chord.","request_id":"demo-1"}
```

The response contains `turn_id`, `conversation_id`, `text` and optional `sources` or `image_id`. Supply the
returned `conversation_id` in subsequent requests. The optional retry key is
scoped to the requesting identity. Repeat the same input with the same key to
retrieve a committed answer, including after restart. A different input returns
409. A failed call never commits a partial row. If an upstream failure occurs
before commit, a retry can repeat inference.

| Endpoint | Contract |
| --- | --- |
| POST /v1/actions/{id}/confirm | Empty JSON object. Apply the exact reviewed action once |
| POST /v1/actions/{id}/cancel | Empty JSON object. Cancel a pending proposal |
| POST /v1/images | JSON with `prompt` (up to 1024 bytes) and optional `request_id`. Returns 202 with a turn and `image_id` |
| GET /v1/images | Up to 50 permitted recent jobs, newest first |
| GET /v1/images/{id} | State, ID, owner and timestamps |
| GET /v1/images/{id}/png | PNG when ready, 202 while pending, 502 on failure |
| GET /v1/images/{id}/preview | 240 × 240 RGB565 big-endian. Use `latest` for the drawing client's latest request |
| GET /v1/conversations | Recent conversation summaries |
| GET /v1/conversations/{id} | Recent exchanges, earliest first |
| POST /v1/turns | JSON, maximum 8192 bytes of user text |
| POST /v1/turns/spoken?voice=af_heart | Same JSON input as turns, returns a short passage and its opening audio |
| GET /v1/audio/dialog | Authenticated WebSocket for one recording, a spoken turn and incremental PCM |
| GET /v1/audio/listen | Authenticated WebSocket upgrade, live partial captions and a final transcript |
| POST /v1/audio/transcriptions | Raw WAV body up to 4 MiB, returns JSON with text |
| GET /v1/firmware/cores3 | Signed 128-byte CoreS3 release header, 404 when unconfigured or unpublished |
| GET /v1/firmware/cores3/image | CoreS3 application bytes, up to 2 MiB |
| POST /v1/audio/speech | JSON with `text` up to 2048 bytes and optional `voice` from `voice_choices`, returns WAV |

The server accepts one chat request and one speech operation concurrently.
Busy requests return 429. Missing conversations return 404. Unconfigured
providers return 503, provider failures return 502 and timeouts return 504.
A selected search that fails produces a short spoken explanation.
The default overall chat timeout is 60 seconds. Status does not guarantee provider
reachability. Verify an actual exchange after changing providers.

### Live listening

When `GET /v1/status` advertises `live_captions`, open a WebSocket at
`/v1/audio/listen` with the same TLS settings as HTTPS.
Include the usual Bearer header on the upgrade. Use one socket per recording.

* Stream mono 16 kHz signed little-endian PCM16 in binary messages, even
  lengths from 2 to 8192 bytes. Send about 5120 bytes per message. Keep the
  total between 10,666 and 1,920,000 bytes (about a third of a second to 60 s).
  Finish within 75 seconds and 1,600 frames, including control frames.
  The extra time allows for connection delays. Release sends the recording
  immediately. Silence during a hold does not end the recording.
* Server text messages starting with `P` replace the entire provisional
  caption. For instance, `Phello` displays “hello”. They may change as
  speech continues. Discard them when the socket closes.
* Send the text message `end` on release. Read until a text message starting
  with `F` arrives. Strip the leading letter to get the final transcript.
  If the socket fails before that, upload the original WAV once. A disconnect
  before `end` abandons the capture.
* Listening alone never queries the chat model, runs search or creates
  history. Send the final transcript separately to the turns API to ask.
  Never use partial captions as instructions. The server accepts one live
  capture at a time and retains no recording on disk.

### Streaming voice turns

Check `voice_dialog` in `/v1/status`. Use `wss://` with the same private
certificate and Bearer header as HTTPS. Open `/v1/audio/dialog` at the
start of a hold. This uses the [listening protocol](#live-listening) through
the final `F` transcript. The socket stays open for the answer. Closing it
before sending the next command discards the transcript.

Within five seconds of receiving `F`, send a single text frame like
`{"voice":"piper_lessac","conversation_id":"…","request_id":"…"}`.
The voice must be advertised by the server. Omit the optional conversation
ID to start a thread. The optional request ID has the same replay semantics
as a normal turn. The model receives the final transcript from this socket.
No other input text, tools or credentials belong in this command.

Read the following **text** messages and associated **binary** frames in order.

| Message | Meaning |
| --- | --- |
| `L` followed by JSON | A spoken segment. Read `text`, `rate` in Hz and `bytes`, then exactly that many bytes of mono signed little-endian PCM16. Each binary frame contains up to 8192 bytes. |
| `A` followed by JSON | Turn metadata including `conversation_id` and the displayed passage in `text`. Private replies are unavailable in history. A proposal can include `editable`, `action_id` and `action_preview`. |
| `D` | End of playback data. A text-only answer is valid when speech synthesis fails. |
| `E` | The turn was interrupted or failed. Close the socket. |

A complete opening sentence or an optional acknowledgement may play **before** `A`.
An acknowledgement uses a regular `L` and PCM and is absent from `A`. The server stores
only finished exchanges. If generation fails after early audio, the listener
may have heard a sentence without a saved exchange. Short replies and replays
can send `A` first. The default aggregate PCM limit is 2 MiB. Clients
that recycle playback buffers can add `"streaming":true` to the voice
command for verbatim playback. The display passage stays within 450 bytes
while successive `L` frames carry the full reading. The stream is bounded
by 30 minutes and 96 MiB of PCM. Close to cancel. To correct a draft, add
`revise_id` to the command and include its original `conversation_id`.
After submitting a turn, never automatically resubmit it on another route.
If the connection drops, the turn might already have committed. Use history
or replay with the original request ID and identical input.

### Spoken turns

Use `GET /v1/status` to check `spoken_turns` and select a voice ID from
`voice_choices`. The spoken endpoint accepts the same authentication,
conversation ID and optional replay key as a regular turn. It occupies
the speech slot during the request. The usual JSON endpoint remains
available for text clients and muted devices.

The server requests a streaming answer and starts speech synthesis at
the first suitable sentence boundary. Only final answer content is used.
Providers returning a single JSON completion work too. Familiar saves
the complete exchange and sources before returning any audio. Replaying
a saved request can synthesize audio again without rerunning the model.

The response has type `application/vnd.familiar.spoken` and fits in 2 MiB.
Read a little-endian unsigned 32-bit length, then that many bytes of
UTF-8 JSON padded with spaces to a multiple of four (at most 4092 bytes).
The object contains `conversation_id`, `text` (up to 450 UTF-8 bytes)
and `opening_bytes` (the length of the spoken prefix in UTF-8 bytes).
The rest of the response is one WAV. An empty audio section means the
text was saved but synthesis failed or the WAV exceeded the size limit.
While playing the opening, trim leading whitespace from the remaining
text and request it from `/v1/audio/speech` using the same voice.

## Deployment

See [deploy/README.md](deploy/README.md) for Podman, Switchyard and migration.

### Answering Side2 questions

Ask “What needs my input?” and “Next question” to hear pending multiple
choice questions. Say “Answer option two” within three minutes in the same
thread. Read the host, session, question and selected answer before tapping
Confirm. A changed or expired question cannot be answered. Oversized
reviews, terminal prompts and free text stay in Side2. These answers go to
the agent asking the question and may authorize real work.

Configure a direct host map in `prompts.json` with the same fields as
`replies.json`. Supply separate `prompt-<host>.token` and
`prompt-<host>-ca.pem` files for each host. Grant only `agent:observe`,
`prompt:read` and `prompt:answer` on that host. Enable `questions` on the
linked speaker only. The local planner can request a question or propose
an option number. It never gets the question text, options or a submit tool.

### Shared SilverBullet memory

“Remember that I prefer tea in the morning” opens a private review. A
confirmed fact is searchable immediately on the linked device and owner.
“Search my memory for tea” searches by keyword. “What do you remember
about Orchid?” checks the existing project notebook first. A local chat
model can also propose a lookup or save. The lookup reads matching excerpts
directly to the caller without passing them into another model call. The
hosted assistants never receive retrieved excerpts.

Prepare a local, operator-reviewed snapshot on the machine with SilverBullet.

```sh
umask 077
python3 tools/silverbullet_sync.py "$SPACE" --review "$PRIVATE/candidates.tsv"
# Review locally. Copy only column one of approved rows into approved.txt.
python3 tools/silverbullet_sync.py "$SPACE" --approved "$PRIVATE/approved.txt" \
  --output "$PRIVATE/library.json"
```

Keep all three files outside the space and repository. Only install
`library.json` in the private connectors folder. Review sentences for
personal, operational and sensitive information. Filters alone cannot
establish suitability for a shared speaker. The exporter scans Memory
and Projects, skips symlinks and excludes new or edited excerpts until
reviewed. Refresh the snapshot and restart the server to update it.

For a locally synchronized space, add `--mounted-space /data/notes/space`
to the export command, using the absolute path **inside** the server.
This prepares a dedicated voice page and its index entry on the source.
Mount the same space and allow atomic staging immediately outside it on
the same filesystem. Only reviewed excerpts still present in their original
pages are returned in this mode. Confirmed facts are queued in Familiar
until the space is connected. Startup and each confirmed save drain the
queue to `Memory/familiar-voice.md` using stable IDs. Reserve that page for
reviewed facts. Delete a synced line to forget it. SilverBullet handles sync.

### Silent daily briefing

Put `{"hour":8,"minute":0}` in `briefing.json` in the private connectors
directory. Restart Familiar with a live Side2 observer and set the IANA
time zone for your home. At 8 AM local time the owner's linked bell inbox
gets one silent snapshot with connected host and agent counts, and up to
three agents waiting for input. If the observer is stale the notice says
so. No automatic audio, model call, prompt text or terminal contents are
involved. A restart within the hour can catch up. The next briefing
replaces yesterday's and acknowledgement survives a restart.

Say “Read my morning briefing” to hear today's snapshot, or a fresh one
if it hasn't run yet. This doesn't dismiss the notice. The same request
works through the CLI and MCP. Existing agent notices stay ahead of it.

### Local Generix Handbook

An optional read-only connector answers “Search the handbook for lilac-hostd”
or “Handbook lilac-ctl pkg pull”. With conversational routing the model can
also choose `handbook_search` for a natural question. Both routes require the
existing **search** permission. Explicit lookups run locally even when the
chat provider or public search is offline.

Build the standalone server in the [Generix Handbook](https://github.com/cl-LILAC/generix-handbook)
checkout with `make mcp`. Stage its trusted `build/lilac-handbook-mcp` beside
the actual Familiar executable on the read-only release mount. Use a reviewed
v2 `handbook.json` with manual aliases under the configured connectors directory.
The dataset supplies only the book. Keep executables out of that writable
directory. Verify both artifact digests before replacing a release. No new
listener, desktop access, Python runtime, bearer token or model grant is needed.

At startup a missing edition leaves the connector disabled. An explicit
Handbook request fails locally if it is unavailable. Each request launches the
fixed sibling with an empty environment, performs the stdio MCP handshake and
requests one user-level excerpt of up to 320 characters within three seconds.
Only private placeholders enter conversation history. Results go to the
caller and speech output directly. To disable the connector, remove the
edition from the configuration and restart through the deployment manager.
For rollback restore the prior executable and matching companion and edition.

Run the integration exercise with a temporary database and loopback service.

```sh
python3 tests/handbook.py target/debug/familiar ../generix-handbook/build/lilac-handbook-mcp ../generix-handbook/build/handbook.json
```
