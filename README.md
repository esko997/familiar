# Familiar

A private, self-hosted personal assistant shipping a **Rust daemon, CLI client, and stdio MCP server** in a single binary.

The daemon owns a local SQLite conversation store, talks to any OpenAI-compatible chat endpoint, supports Whisper STT, Kokoro/Piper TTS, SearXNG web search, `sd-server` picture generation, a zero-build web dashboard, an M5Stack CoreS3 Wi-Fi hardware companion, and optional SIDE2/Switchyard integrations. Start a thread from the CLI or CoreS3 and continue it from an MCP client or HTTPS client under the same identity.

[![Orbit ready on CoreS3 — hold to talk](firmware/cores3/docs/ready.png)](firmware/cores3/README.md)
[![Orbit in CoreS3 Settings](firmware/cores3/docs/orbit.png)](firmware/cores3/README.md#choose-a-companion)
[![Inkwell holding an agent alert envelope](firmware/cores3/docs/inkwell.png)](firmware/cores3/README.md#silent-envelope)

## Key Capabilities

- **Single Rust binary** — Run the HTTPS/HTTP daemon (`familiar serve`), terminal client (`familiar ask`, `speak`, `transcribe`, `agents`, …), or stdio MCP server (`familiar mcp`) from one executable backed by SQLite.
- **Voice & local speech** — Streaming voice dialog over WebSocket (`/v1/audio/dialog`), Whisper transcription, Kokoro presets (`af_heart`, `bf_emma`, `am_puck`, `bm_fable`, `am_fenrir`), plus an optional [local speech bundle](speech/README.md) adding live captions, Piper fast voices, and Vulkan Whisper Small Q8.
- **M5Stack CoreS3 companion** — Standalone Wi-Fi touch companion with hold-to-talk streaming, companion personas, audio-reactive faces, image previews, silent agent alert envelopes, watch bells, and signed Wi-Fi OTA updates ([firmware guide](firmware/cores3/README.md)).
- **Built-in Web Dashboard** — Zero-build HTTPS UI with Overview, live Activity timings, read-only SIDE2 Agents feed, opt-in Picture Gallery, and opt-in Conversation viewer scoped by dedicated read-only tokens ([dashboard docs](docs/OPERATIONS.md#web-dashboard)).
- **Web Search & Pictures** — Optional SearXNG JSON web search with date-aware news filtering and source citations, plus explicit review-and-confirm image generation against a private `sd-server` ([operations docs](docs/OPERATIONS.md)).
- **Optional Fleet & Memory Connectors** — Opt-in [SIDE2 fleet monitoring, watches, dispatch, and workspace creation](docs/SIDE2.md), [cross-device personal workspace awareness](docs/awareness.md), [Phase A model-directed tool harness](docs/tool-harness.md), Switchyard Notes, SilverBullet memory sync, and local Generix Handbook lookups.

## Architecture & Security Model

```text
CLI / MCP (stdio) / Web Dashboard / CoreS3 (Wi-Fi)
                 │  HTTPS + Bearer token (per-identity scopes)
                 ▼
         familiar serve  ──► SQLite (conversations, images, watches, receipts)
         ├── OpenAI-compatible LLM (/v1/chat/completions)
         ├── Whisper STT & Kokoro TTS (or optional local speech workers)
         ├── SearXNG JSON search & sd-server txt2img (optional)
         └── SIDE2 / Switchyard / SilverBullet / Handbook connectors (opt-in)
```

- **Scoped identities:** A private `devices.json` registry issues independent bearer tokens with least-privilege scopes (`chat`, `search`, `agents`, `notes`, `images`, `dashboard`, `publish`, etc.).
- **Human-in-the-loop writes:** Spoken Switchyard notes, image generation, SIDE2 agent launches, workspace creation, watches, and prompt answers always produce a short-lived preview that requires explicit confirmation—models cannot confirm actions.
- **Private by default:** The daemon binds to loopback unless configured for HTTPS, keeps conversation history in local SQLite, and keeps optional connectors disabled until explicitly staged and configured.

## Quickstart

### 1. Build & Test

Requires Rust (edition 2024), a C compiler for SQLite, Python 3, and OpenSSL 3 (for integration tests):

```sh
cargo fmt --check
cargo clippy --locked --all-targets -j 4 -- -D warnings
cargo test --locked -j 4 -- --test-threads=1
cargo build --locked --release -j 4
python3 tests/smoke.py target/release/familiar
```

Additional offline integration suites live in `tests/` (`dispatch.py`, `conversation.py`, `replies.py`, `continuity.py`, `awareness.py`, `awareness_fleet.py`, `harness.py`, and optional browser checks via `tests/dashboard.py`).

### 2. Run a Local Instance

Initialize a mode-`0600` owner token once, then start the daemon pointing at your OpenAI-compatible chat provider (and optional Whisper/Kokoro endpoints):

```sh
bin=$PWD/target/release/familiar
export FAMILIAR_TOKEN_FILE=$PWD/data/familiar.token
export FAMILIAR_URL=http://127.0.0.1:8787

"$bin" init
"$bin" serve \
  --llm http://127.0.0.1:18190/v1 \
  --model "<model-alias-from-/v1/models>" \
  --stt http://127.0.0.1:8881/v1 \
  --tts http://127.0.0.1:8880/v1
```

By default `serve` stores data in `data/familiar.db`, binds only to loopback, and requires a token file. Omit `--stt` or `--tts` to run text-only. Set `FAMILIAR_MODEL` or `--model` to match the alias advertised by your provider at `/v1/models` (see `familiar serve --help` and [docs/OPERATIONS.md](docs/OPERATIONS.md#choosing-a-chat-model)).

### 3. CLI Usage

```sh
familiar status
familiar ask 'What notes are in C major seven?'
familiar ask -c CONVERSATION_UUID 'Transpose that chord up one whole step.'
familiar list
familiar history CONVERSATION_UUID
familiar speak 'Ready when you are.' --voice bf_emma -o greeting.wav
familiar transcribe greeting.wav
familiar agents
```

For HTTPS servers with a [self-signed certificate](deploy/README.md#self-signed-https), pin the public cert over an authenticated channel:

```sh
export FAMILIAR_URL=https://assistant.example:8787
export FAMILIAR_TOKEN_FILE="$HOME/.config/familiar/client.token"
export FAMILIAR_CA_CERT="$HOME/.config/familiar/server.pem"
familiar status
```

Keep Familiar private and use HTTPS across the network—bearer tokens authenticate every `/v1` request, and prompts/answers persist in SQLite.

### 4. Connect an MCP Client

Configure any stdio MCP client with the binary's absolute path and `mcp` argument (passing `FAMILIAR_URL`, `FAMILIAR_TOKEN_FILE`, and optional `FAMILIAR_CA_CERT` in the environment):

```toml
[mcp_servers.familiar]
command = "/absolute/path/to/familiar"
args = ["mcp"]
```

Running `familiar mcp` connects to the running daemon without opening a port and exposes chat, history, confirmation, drawing, dashboard, and SIDE2 tools. See the full tool table in [docs/API.md](docs/API.md#mcp-server).

## Documentation

| Guide | Contents |
| --- | --- |
| [docs/OPERATIONS.md](docs/OPERATIONS.md) | Chat models, conversational routing, scoped device tokens (`devices.json`), Web Dashboard, Switchyard Notes, Pictures, SearXNG web search, project memory & continuity, SilverBullet sync, daily briefings, and local Generix Handbook |
| [docs/SIDE2.md](docs/SIDE2.md) | SIDE2 agent status feed, direct observer, hosted assistants (`codex`/`claude`/`agy`), reading agent replies, watches, scoped dispatch, workspace creation, and answering prompts |
| [docs/API.md](docs/API.md) | HTTP endpoints, retry semantics, live listening WebSocket, streaming voice turns, spoken turns framing, and complete MCP tool reference |
| [docs/awareness.md](docs/awareness.md) | Opt-in cross-device personal SIDE2 workspace, rolling digest, thread notices, and private preferences |
| [docs/tool-harness.md](docs/tool-harness.md) | Opt-in Phase A model-directed SIDE2 read harness, budgets, disclosure rules, and trace diagnostics |
| [firmware/cores3/README.md](firmware/cores3/README.md) | M5Stack CoreS3 touch companion setup, companions, silent alerts, pictures, and signed Wi-Fi OTA updates |
| [speech/README.md](speech/README.md) | Optional local speech workers (Sherpa-ONNX Zipformer captions, Piper fast voices, whisper.cpp Vulkan) |
| [deploy/README.md](deploy/README.md) | Self-signed HTTPS setup, rootless Podman image, Switchyard deployment, and migration notes |
| [deploy/tailnet/README.md](deploy/tailnet/README.md) | Optional private Tailscale listener for phone access |
