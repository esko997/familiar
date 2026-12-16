# Familiar

A personal assistant with a Rust daemon, a command line client and a stdio MCP
server. All three ship in one executable. The daemon owns the SQLite store and
talks to an OpenAI-compatible chat server. It supports Whisper, Kokoro and
[web search through SearXNG](#web-search). Start a thread from the CLI and continue it from an MCP client or
any device that can send HTTPS requests.

The [CoreS3 companion](firmware/cores3/README.md) is a standalone Wi-Fi client.
Hold the touchscreen to speak, release to ask and tap once to stop a pending
response or interrupt playback. Tilt the board to see the companion react.
The display sleeps after 90 seconds at rest. Lift or tap to wake it.
Double-tap to [choose a companion](firmware/cores3/README.md#choose-a-companion),
preview its voice, adjust the volume or install a
[signed Wi-Fi update](firmware/cores3/README.md#firmware-updates).

[![Ready, hold to talk](firmware/cores3/docs/ready.png)](firmware/cores3/README.md)
[![Moss in Settings](firmware/cores3/docs/moss.png)](firmware/cores3/README.md#choose-a-companion)

## Use the installed client

```sh
familiar status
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
The optional [speech bundle](speech/README.md) adds a shared Fast voice
(`piper_lessac`), live captions and optional GPU transcription. Omit the flag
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

Keep Familiar private and use HTTPS across the network. A bearer token grants
access to the entire personal store. Plain HTTP exposes tokens, text and audio
to anyone able to observe the connection. Prompts and answers persist in SQLite.
The daemon processes audio in memory. Providers may have their own logging policies.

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
```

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
can skip search planning. With search enabled, a short model call otherwise
uses the current question and local
clock to choose news, general search or a direct answer. That decision
does not receive previous messages. Familiar sends a generated keyword query
and filters to the configured endpoint. SearXNG may forward keywords to public
search engines. Keep sensitive information out of search questions. Say
“don't search” to keep a specific question off the web. Omit the search URL
to disable all web lookups.

A daily news request filters for results with a reported age or timestamp
within the past 24 hours. Availability depends on the engines. Familiar uses
up to six distinct results and summarizes titles and snippets. It does not
visit the linked pages. If search fails or finds nothing suitable, it tells
you. The answer can still contain mistakes.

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

The response contains `turn_id`, `conversation_id`, `text` and optional `sources`. Supply the
returned `conversation_id` in subsequent requests. The optional retry key is
global to this personal instance. Repeat the same input with the same key to
retrieve a committed answer, including after restart. A different input returns
409. A failed call never commits a partial row. If an upstream failure occurs
before commit, a retry can repeat inference.

| Endpoint | Contract |
| --- | --- |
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
  total between 10,666 and 480,000 bytes (about a third of a second to 15 s).
  Finish within 22 seconds and 400 audio frames.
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
| `A` followed by JSON | A complete saved turn. Contains `conversation_id` and the displayed passage in `text`. Use history to retrieve the full answer and sources. |
| `D` | End of playback data. A text-only answer is valid when speech synthesis fails. |
| `E` | The turn was interrupted or failed. Close the socket. |

A complete opening sentence may play **before** `A`. The server stores
only finished exchanges. If generation fails after early audio, the listener
may have heard a sentence without a saved exchange. Short replies and replays
can send `A` first. The aggregate PCM limit is 2 MiB. Close to cancel.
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
