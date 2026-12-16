# Familiar

A personal assistant with a Rust daemon, a command line client and a stdio MCP
server. All three ship in one executable. The daemon owns the SQLite store and
talks to an OpenAI-compatible chat server, with optional Whisper and Kokoro
services. Clients only need the Familiar address and a token file.

## Use the installed client

```sh
familiar status
familiar ask 'What notes are in C major seven?'
familiar ask -c CONVERSATION_UUID 'Transpose that chord up one whole step.'
familiar list
familiar history CONVERSATION_UUID
familiar speak 'Ready when you are.' -o greeting.wav
familiar transcribe greeting.wav
```

The Linux client reads `FAMILIAR_URL` and `FAMILIAR_TOKEN_FILE`. A client
token grants access to the entire personal store. Protect it like a password.
Use a trusted LAN, an encrypted tunnel or a TLS reverse proxy. Plain HTTP
does not encrypt the token, transcript or audio. Keep this service off the
public internet. Prompts and answers persist in SQLite until the operator removes
the database. The daemon processes audio in memory. A provider may have its own
logging policy.

## Connect an MCP client

Configure a stdio server with the binary's absolute path and the argument
`mcp`. With the preconfigured workstation launcher the following is sufficient.

```toml
[mcp_servers.familiar]
command = "/home/swatson/.local/bin/familiar"
args = ["mcp"]
```

With a standalone executable also set `FAMILIAR_URL` and `FAMILIAR_TOKEN_FILE`
in the client process. The SDK handles the handshake. Standard output is
reserved for protocol messages. Starting an MCP server does not start another
daemon or open another port.

| Tool | Arguments | Effect |
| --- | --- | --- |
| `familiar_status` | none | Reports the version, model and configured audio providers |
| `familiar_conversations` | none | Lists up to 50 recent threads with counts and Unix timestamps |
| `familiar_history` | `conversation_id` | Reads the last 50 exchanges in chronological order |
| `familiar_ask` | `text`, optional `conversation_id`, `request_id` | Sends a prompt and saves a complete exchange |

Treat returned model text as content. The service cannot run shell commands or
invoke tools. Model context is limited to the most recent eight complete
exchanges in the selected conversation. This version supports batch audio.
Real-time streaming, long-term semantic memory and device firmware are future work.

## Build and test on Linux

Use the locked dependencies, Rust edition 2024, a C compiler for SQLite and Python
3 for integration tests. The packaged release was built in a Rust bookworm
container for x86-64 Linux. Use a bookworm-compatible build for the Debian
runtime image. Follow the machine's build budget when scheduling these commands.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -j 4 -- -D warnings
cargo test --locked -j 4 -- --test-threads=1
cargo build --locked --release -j 4
python3 tests/smoke.py target/release/familiar
```

The smoke test uses a temporary token, two loopback ports and a local provider
fixture. It checks authentication, request limits, failure handling, retry
keys, all MCP tools, shared conversation state, speech I/O and a cold restore.
It does not contact the real providers.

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

The response contains `turn_id`, `conversation_id` and `text`. Supply the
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
| POST /v1/audio/transcriptions | Raw WAV body up to 4 MiB, returns JSON with text |
| POST /v1/audio/speech | JSON with text up to 2048 bytes, returns WAV |

The server accepts one chat request and one speech operation concurrently.
Busy requests return 429. Missing conversations return 404. Unconfigured
providers return 503, provider failures return 502 and timeouts return 504.
The default upstream timeout is 60 seconds. Status does not guarantee provider
reachability. Verify an actual exchange after changing providers.

## Deployment

See [deploy/README.md](deploy/README.md) for Podman, Switchyard and migration.
