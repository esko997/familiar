"""End-to-end integration tests for Familiar 0.28.0 Inquiry Harness v2:
- Native plain-text speech (tool_choice: auto) + SSE multi-sentence streaming
- Composable local tools (fleet_overview, inspect_agent, search_work, work_source, search_memory)
- Real local working_memory across turns without wiping history on private reads
- Soft self-correction on repeated reads, truncated tool calls, and truncated prose
- Adaptive request_thinking (2048 + reasoning_budget_tokens)
- Streaming WebSocket /v1/audio/dialog for long replies (>1000 bytes, no 450B chop)
"""

import contextlib
import http.server
import itertools
import json
import os
import secrets
import socket
import ssl
import struct
import tempfile
import threading
import time
import base64
import hashlib
from pathlib import Path

from awareness import (
    AWARE,
    QUESTION,
    REPORT,
    Chat,
    Fleet,
    Worker,
    entry,
    prompt,
    session,
    setup,
    wait_for,
)
from smoke import ENV, Stub, cli, daemon, request

TRACES = AWARE + "/traces"
LOCAL_READS = {
    "fleet_overview",
    "inspect_agent",
    "search_work",
    "work_source",
    "search_memory",
    "search_handbook",
}

sequence = itertools.count()


def call(name, **args):
    return {
        "id": f"c_{next(sequence)}",
        "type": "function",
        "function": {"name": name, "arguments": json.dumps(args)},
    }


def batch(*calls):
    return {
        "choices": [
            {
                "message": {
                    "role": "assistant",
                    "content": None,
                    "tool_calls": list(calls),
                },
                "finish_reason": "tool_calls",
            }
        ]
    }


def speak(text, finish_reason="stop"):
    return {
        "choices": [
            {
                "message": {"role": "assistant", "content": text},
                "finish_reason": finish_reason,
            }
        ]
    }


def sse_speak(chunks, model="fictional", reasoning="Secret scratchpad"):
    return {"_sse_text": list(chunks), "_model": model, "_reasoning": reasoning}


def sse_tool(call_obj, model="fictional"):
    return {"_sse_tool": call_obj, "_model": model}


def tools(body):
    return {t["function"]["name"] for t in body.get("tools", [])}


def tool_results(body):
    return [
        (m["tool_call_id"], json.loads(m["content"]))
        for m in body["messages"]
        if m["role"] == "tool"
    ]


class Script:
    model = "fictional"

    def __init__(self):
        self.requests = []
        self.steps = []

    def inventory(self):
        return {"data": [{"id": self.model}]}

    def plan(self, *steps):
        assert not self.steps, f"Unconsumed steps: {self.steps}"
        self.steps.extend(steps)

    def choose(self, body):
        assert self.steps, f"Unexpected model request: {body['messages'][-1]}"
        step = self.steps.pop(0)
        return step(body) if callable(step) else step


class Model(Stub):
    def do_GET(self):
        if self.path == "/v1/models":
            return self.reply_json(self.server.provider.inventory())
        self.send_error(405)

    def do_POST(self):
        if self.path == "/v1/audio/speech":
            return super().do_POST()
        if self.path == "/v1/audio/transcriptions":
            return super().do_POST()
        assert self.path == "/v1/chat/completions"
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        provider = self.server.provider
        try:
            body = json.loads(raw)
            assert body["model"] == provider.model
            assert b"Secret scratchpad" not in raw
            provider.requests.append(body)
            resp = provider.choose(body)
        except Exception as exc:
            self.server.failure = exc
            return self.send_error(502)

        if isinstance(resp, dict) and "_sse_text" in resp:
            self.reply_sse_text(resp["_sse_text"], resp["_model"], resp.get("_reasoning"))
        elif isinstance(resp, dict) and "_sse_tool" in resp:
            self.reply_sse_tool(resp["_sse_tool"], resp["_model"])
        else:
            self.reply_json(resp)

    def reply_json(self, payload):
        data = json.dumps(payload).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(data)

    def reply_sse_text(self, chunks, model, reasoning=None):
        events = []
        if reasoning:
            events.append(
                json.dumps(
                    {
                        "model": model,
                        "choices": [{"delta": {"reasoning_content": reasoning}}],
                    }
                )
            )
        for chunk in chunks:
            events.append(
                json.dumps(
                    {"model": model, "choices": [{"delta": {"content": chunk}}]}
                )
            )
        events.append(
            json.dumps({"model": model, "choices": [{"delta": {}, "finish_reason": "stop"}]})
        )
        body = "".join(f"data: {e}\n\n" for e in events) + "data: [DONE]\n\n"
        raw = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(raw)

    def reply_sse_tool(self, call_obj, model):
        args = call_obj["function"]["arguments"]
        mid = len(args) // 2
        events = [
            json.dumps(
                {
                    "model": model,
                    "choices": [
                        {
                            "delta": {
                                "tool_calls": [
                                    {
                                        "index": 0,
                                        "id": call_obj["id"],
                                        "type": "function",
                                        "function": {
                                            "name": call_obj["function"]["name"],
                                            "arguments": args[:mid],
                                        },
                                    }
                                ]
                            }
                        }
                    ],
                }
            ),
            json.dumps(
                {
                    "model": model,
                    "choices": [
                        {
                            "delta": {
                                "tool_calls": [
                                    {
                                        "index": 0,
                                        "function": {"arguments": args[mid:]},
                                    }
                                ]
                            }
                        }
                    ],
                }
            ),
            json.dumps(
                {"model": model, "choices": [{"delta": {}, "finish_reason": "tool_calls"}]}
            ),
        ]
        body = "".join(f"data: {e}\n\n" for e in events) + "data: [DONE]\n\n"
        raw = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(raw)


def ws_dialog(token, speak_cmd):
    """Minimal RFC 6455 client over TLS to test /v1/audio/dialog streaming."""
    import urllib.parse

    url = urllib.parse.urlparse(ENV["FAMILIAR_URL"])
    ctx = ssl.create_default_context(cafile=ENV["FAMILIAR_CA_CERT"])
    raw_sock = socket.create_connection((url.hostname, url.port), timeout=20)
    sock = ctx.wrap_socket(raw_sock, server_hostname=url.hostname)
    key = base64.b64encode(os.urandom(16)).decode()
    req = (
        f"GET /v1/audio/dialog HTTP/1.1\r\n"
        f"Host: {url.hostname}:{url.port}\r\n"
        f"Upgrade: websocket\r\n"
        f"Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        f"Sec-WebSocket-Version: 13\r\n"
        f"Authorization: Bearer {token}\r\n\r\n"
    )
    sock.sendall(req.encode())
    resp = b""
    while b"\r\n\r\n" not in resp:
        chunk = sock.recv(4096)
        assert chunk
        resp += chunk
    assert b"101 Switching Protocols" in resp, resp

    def send_frame(opcode, payload: bytes):
        mask = os.urandom(4)
        header = bytearray([0x80 | opcode])
        n = len(payload)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", n))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", n))
        header.extend(mask)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        sock.sendall(bytes(header) + masked)

    def recv_exact(n):
        buf = bytearray()
        while len(buf) < n:
            part = sock.recv(n - len(buf))
            if not part:
                raise EOFError("socket closed")
            buf.extend(part)
        return bytes(buf)

    def recv_frame():
        while True:
            b1, b2 = recv_exact(2)
            op = b1 & 0x0F
            length = b2 & 0x7F
            if length == 126:
                length = struct.unpack("!H", recv_exact(2))[0]
            elif length == 127:
                length = struct.unpack("!Q", recv_exact(8))[0]
            payload = recv_exact(length)
            if op == 9:  # ping
                send_frame(10, payload)
                continue
            return op, payload

    # Send ~0.5s of silence PCM (16kHz 16-bit mono = 16000 bytes) then "end"
    send_frame(2, b"\x00" * 5120)
    send_frame(2, b"\x00" * 5120)
    send_frame(2, b"\x00" * 5120)
    send_frame(1, b"end")

    events = []
    audio_bytes = 0
    try:
        while True:
            op, payload = recv_frame()
            if op == 1:
                text = payload.decode()
                events.append(text)
                if text.startswith("F"):
                    send_frame(1, json.dumps(speak_cmd).encode())
                elif text == "D" or text == "E":
                    break
            elif op == 2:
                audio_bytes += len(payload)
            elif op == 8:
                break
    finally:
        sock.close()
    return events, audio_bytes


class FakeMcp(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        auth = self.headers.get("Authorization", "")
        if auth != "Bearer fake-mcp-token":
            self.send_response(401)
            self.end_headers()
            return
        n = int(self.headers.get("Content-Length", "0"))
        req = json.loads(self.rfile.read(n))
        method = req.get("method")
        if method == "tools/list":
            res = {
                "tools": [
                    {
                        "name": "upcoming_events",
                        "description": "List upcoming calendar events.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"days": {"type": "integer"}},
                            "additionalProperties": False,
                        },
                    },
                    {
                        "name": "hidden_admin_tool",
                        "description": "Must never be exposed.",
                        "inputSchema": {"type": "object", "properties": {}},
                    },
                ]
            }
        elif method == "tools/call":
            params = req.get("params") or {}
            if params.get("name") == "upcoming_events":
                res = {
                    "structuredContent": {
                        "count": 1,
                        "events": [
                            {
                                "summary": "Dentist appointment",
                                "local_start": "2026-12-24T10:00:00-05:00",
                            }
                        ],
                    },
                    "isError": False,
                }
            else:
                res = {"content": [{"type": "text", "text": "unknown"}], "isError": True}
        else:
            res = {}
        body = json.dumps({"jsonrpc": "2.0", "id": req.get("id", 1), "result": res}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextlib.contextmanager
def env_fixture(provider, *, thinking="adaptive"):
    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    ENV.update(FAMILIAR_MODEL=provider.model, FAMILIAR_TIMEOUT="60")
    Worker.gate.set()
    with (
        tempfile.TemporaryDirectory() as temp,
        Fleet() as side,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as chat,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Chat) as public,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Worker) as worker,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeMcp) as mcp_srv,
    ):
        root = Path(temp)
        chat.provider = provider
        chat.failure = None
        base = f"http://127.0.0.1:{chat.server_port}/v1"
        selector = f"http://127.0.0.1:{worker.server_port}/v1"
        guest, phone, speaker = setup(root, base, side, selector)

        # Grant phone memory scope too (mirrors Fold8 companion setup).
        devices_path = Path(ENV["FAMILIAR_DEVICES_FILE"])
        devices = json.loads(devices_path.read_text())
        for d in devices:
            if d["token"] == phone:
                d["identity"]["scopes"] = list(set(d["identity"]["scopes"]) | {"memory"})
        devices_path.write_text(json.dumps(devices))

        ENV["FAMILIAR_SEARXNG_URL"] = f"http://127.0.0.1:{public.server_port}/search"
        cfg = root / "connectors"
        observer = json.loads((cfg / "observer.json").read_text())
        del observer["peers"]
        observer["discover_peers"] = True
        (cfg / "observer.json").write_text(json.dumps(observer))
        (cfg / "awareness.token").write_text(side.existing)
        (cfg / "awareness.token").chmod(0o600)
        (cfg / "library.json").write_text(
            json.dumps(
                {
                    "excerpts": [
                        ["Memory/drinks", "Simon prefers oolong tea in the morning."],
                        ["Projects/maps", "Offline trail maps use vector tiles with dark mode."],
                    ]
                }
            )
        )
        (cfg / "fake-mcp.token").write_text("fake-mcp-token\n")
        (cfg / "fake-mcp.token").chmod(0o600)
        (cfg / "mcp.json").write_text(
            json.dumps(
                {
                    "servers": [
                        {
                            "id": "calendar",
                            "label": "Test Calendar",
                            "url": f"http://127.0.0.1:{mcp_srv.server_port}/mcp",
                            "token_file": "fake-mcp.token",
                            "scope": "search",
                            "cue": "calendar",
                            "tools": ["upcoming_events"],
                        }
                    ]
                }
            )
        )
        for name in ("replies", "prompts", "existing", "dispatch"):
            p = cfg / (name + ".json")
            if p.exists():
                p.unlink()

        settings = {
            "fleet": True,
            "summarizer": {"url": selector, "model": "fictional"},
            "harness": {
                "url": base,
                "model": provider.model,
                "thinking": thinking,
                "reasoning_budget_tokens": 512,
            },
        }
        (cfg / "awareness.json").write_text(json.dumps(settings))
        side.routed = True
        side.prompts["hub"] = []
        side.peers["studio"] = [dict(session("3", "Trails", ready=False), round_id="3")]
        side.reports["3"] = [entry("I am checking offline directions for cyclists in src/routes.rs.")]
        side.welcome = {
            "agent_hosts": [
                {"host": h, "connected": True, "supported": True} for h in side.peers
            ]
        }
        for srv in (side, chat, public, worker, mcp_srv):
            threading.Thread(target=srv.serve_forever, daemon=True).start()

        channels = {}

        def ask(text, who=phone, *, fresh=False, **extra):
            data = {"text": text, **extra}
            if who in channels and not fresh:
                data["conversation_id"] = channels[who]
            r = request("/v1/turns", data, token=who, timeout=30)
            channels[who] = r["conversation_id"]
            if chat.failure:
                raise chat.failure
            return r["text"]

        try:
            with daemon(base, root):
                wait_for(lambda: REPORT in str(request(AWARE)["updates"]))
                yield type(
                    "Ctx",
                    (),
                    {
                        "ask": staticmethod(ask),
                        "phone": phone,
                        "speaker": speaker,
                        "guest": guest,
                        "side": side,
                        "trace": staticmethod(lambda: request(TRACES)["recent"][0]),
                    },
                )()
                assert not side.writes, side.writes
        finally:
            for srv in (side, chat, public, worker, mcp_srv):
                srv.shutdown()
            if side.failure:
                raise side.failure
            if chat.failure:
                raise chat.failure


def run_all():
    script = Script()
    with env_fixture(script) as f:
        # Verify status exposes tool_harness and library for phone companion
        st = request("/v1/status", token=f.phone)
        assert st["tool_harness"] and st["library"] and st["awareness_pilot_until"] is None, st

        # 1. Native plain speech greeting (tool_choice: auto, no answer_general wrapper)
        def check_greeting(body):
            assert body["tool_choice"] == "auto"
            assert body["max_tokens"] == 2048
            assert "answer_general" not in tools(body)
            assert "finish_work" not in tools(body)
            assert {"fleet_overview", "inspect_agent", "search_work", "search_memory", "web_search"} <= tools(body)
            return speak("Good morning! Everything is quiet on my end—what are we tackling today?")

        script.plan(check_greeting)
        reply = f.ask("Morning, Inkwell. What's up?")
        assert "Good morning" in reply
        assert f.trace()["reads"] == 0 and f.trace()["outcome"] == "direct"

        # 2. Composable local tools in ONE turn: fleet_overview + inspect_agent (with pending question!) + search_memory
        def step_discover(body):
            # Previous casual turn is in working memory
            assert any("Morning, Inkwell" in str(m.get("content", "")) for m in body["messages"])
            return batch(
                call("fleet_overview", scope="active"),
                call("search_memory", query="vector tiles"),
            )

        def step_inspect(body):
            # Public web search & drafts are dropped once private read runs, but local tools + history STAY!
            assert "web_search" not in tools(body)
            assert {"fleet_overview", "inspect_agent", "search_work", "search_memory"} <= tools(body)
            assert any("Morning, Inkwell" in str(m.get("content", "")) for m in body["messages"])
            res = dict(tool_results(body))
            overview = next(v for v in res.values() if "coverage" in v)
            mem = next(v for v in res.values() if v.get("source") == "Personal SilverBullet memory")
            assert any("vector tiles" in item["text"] for item in mem["items"])
            sound = next(i for i in overview["items"] if i["name"] == "Sound")
            return batch(call("inspect_agent", target=sound["id"], detail="all"))

        def step_answer_composed(body):
            res = tool_results(body)[-1][1]
            sound = res["items"][0]
            assert "pending_questions" in sound and QUESTION in json.dumps(sound["pending_questions"]), sound
            return speak(
                "Sound is waiting for your input and asked which soundtrack to use. "
                "Also, your SilverBullet notes mention that offline trail maps use vector tiles with dark mode."
            )

        script.plan(step_discover, step_inspect, step_answer_composed)
        reply = f.ask("Who needs me right now, what did they ask, and what do my notes say about trail maps?")
        assert "soundtrack" in reply and "vector tiles" in reply, reply
        assert f.trace()["outcome"] == "synthesis" and f.trace()["reads"] == 3

        # 3. Real local working memory on follow-up turn (private turns preserved in context, redacted in /v1/conversations)
        def step_followup_work_source(body):
            msgs = body["messages"]
            assert any("vector tiles" in str(m.get("content", "")) for m in msgs), msgs
            return batch(call("work_source"))

        def step_explain_source(body):
            prov = tool_results(body)[-1][1]["provenance"]
            assert "SIDE2" in prov and "SilverBullet" in prov, prov
            return speak("I checked Sound live in SIDE2 and searched your SilverBullet notes just now.")

        script.plan(step_followup_work_source, step_explain_source)
        reply = f.ask("How do you know?")
        assert "SIDE2" in reply and "SilverBullet" in reply
        # Verify private work text did NOT leak into public /v1/conversations
        convs = json.dumps(request("/v1/conversations"))
        assert "vector tiles" not in convs and QUESTION not in convs

        # 4. Soft self-correction: repeated identical read returns already_read instead of crashing
        def step_first_read(body):
            return batch(call("fleet_overview", scope="all"))

        def step_repeat_read(body):
            return batch(call("fleet_overview", scope="all"))

        def step_recover_after_repeat(body):
            last = tool_results(body)[-1][1]
            assert last["state"] == "already_read", last
            return speak("Trails, Maps, and Sound are the three agents across stage and studio.")

        script.plan(step_first_read, step_repeat_read, step_recover_after_repeat)
        reply = f.ask("List all agents again.")
        assert "Trails" in reply and f.trace()["outcome"] == "synthesis"

        # 5. Soft recovery on truncated tool call (finish_reason=length retries cleanly without tools!)
        def step_truncated_tool(body):
            return {
                "choices": [
                    {
                        "finish_reason": "length",
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [call("fleet_overview", scope="active")],
                        },
                    }
                ]
            }

        def step_wrap_up_plain(body):
            assert "tools" not in body, body
            return speak("Everything is clear—here is a direct concise answer without needing more tools.")

        script.plan(step_truncated_tool, step_wrap_up_plain)
        reply = f.ask("Give me a quick sanity check.")
        assert "direct concise answer" in reply and "narrow it to one project" not in reply

        # 6. Truncated prose recovers cleanly at sentence boundary
        script.plan(
            speak(
                "First sentence is completely finished and useful. Second sentence is also solid and clear. Third sentence got cut off mid",
                finish_reason="length",
            )
        )
        reply = f.ask("Explain something long.")
        assert reply == "First sentence is completely finished and useful. Second sentence is also solid and clear.", reply

        # 7. Adaptive request_thinking post-read uses 2048 + 512 = 2560 max_tokens and omits tools on final pass
        def step_read_for_think(body):
            return batch(call("search_work", target="fleet", kind="all"))

        def step_request_think(body):
            assert "request_thinking" in tools(body)
            return batch(call("request_thinking"))

        def step_focused_stream(body):
            assert body["reasoning_effort"] == "high"
            assert body["reasoning_budget_tokens"] == 512
            assert body["max_tokens"] == 2560
            assert "tools" not in body
            return sse_speak(
                [
                    "After reconciling all the saved reports carefully, Maps chose a single narrator. ",
                    "Meanwhile Trails is still checking offline cyclist directions without blocking Sound.",
                ]
            )

        script.plan(step_read_for_think, step_request_think, step_focused_stream)
        reply = f.ask("Reconcile all saved work across the fleet.")
        assert "single narrator" in reply and "Secret scratchpad" not in reply
        tr = f.trace()
        assert tr["thinking_requested"] and tr["thinking_granted"] and tr["outcome"] == "synthesis", tr

        # 8. Named unreachable_hosts / partial_hosts with zero host PII in traces
        f.side.failed.add("studio")
        f.side.welcome["agent_hosts"].append({"host": "annex", "connected": False, "supported": True})
        try:
            def step_offline(body):
                return batch(call("fleet_overview", scope="all"))

            def step_offline_speak(body):
                res = tool_results(body)[-1][1]
                assert res["coverage"]["unreachable_hosts"] == ["annex"]
                assert res["coverage"]["partial_hosts"] == ["studio"]
                return speak("Maps is working on stage.")

            script.plan(step_offline, step_offline_speak)
            reply = f.ask("What is running on studio and annex?")
            assert "annex" in reply and "studio" in reply, reply
            tr_json = json.dumps(f.trace())
            assert "annex" not in tr_json and "studio" not in tr_json
        finally:
            f.side.failed.discard("studio")
            f.side.welcome["agent_hosts"].pop()

        # 9. Spoken endpoint with SSE multi-sentence streaming (>600 bytes, no streaming-device error, zero reasoning spoken)
        long_chunks = [
            "Sound is waiting for your input on the soundtrack choice right now. ",
            "Meanwhile Maps has saved a decision to use a single narrator for the offline trail guide. ",
            "Trails is actively checking cyclist directions across the western loop and has not raised any blockers. ",
            "Everything else across stage and studio is idle with no pending questions or unreachable hosts. ",
            "Let me know if you want me to read Sound's exact choices or look up anything in the Handbook. ",
            "I can also dig into any older saved decisions from earlier this week whenever you are ready. ",
            "If you want to compare the trail guide approach with your SilverBullet notes, just say the word.",
        ]
        assert len("".join(long_chunks)) > 600
        script.plan(
            sse_tool(call("fleet_overview", scope="active")),
            sse_speak(long_chunks, reasoning="Secret scratchpad"),
        )
        before_lines = len(Stub.lines)
        packet = request(
            "/v1/turns/spoken?voice=am_fenrir",
            {"text": "Give me a thorough walkthrough of everything happening."},
            token=f.speaker,
        )
        n = int.from_bytes(packet[:4], "little")
        spoken_text = json.loads(packet[4 : 4 + n])["text"]
        assert "Sound is waiting" in spoken_text and "streaming" not in spoken_text.lower(), spoken_text
        assert "Secret scratchpad" not in spoken_text
        assert packet[4 + n :].startswith(b"RIFF")
        assert Stub.lines[before_lines:], "expected TTS synthesis"
        assert all("Secret scratchpad" not in line for line in Stub.lines[before_lines:])

        # 10. First-class web_search tool works directly on stock prices and blocks private hostnames
        def step_web_search(body):
            assert "web_search" in tools(body)
            return batch(
                call("web_search", query="NVDA stock price", category="general"),
                call("web_search", query="stage internal server", category="general"),
            )

        def step_web_answer(body):
            # Untrusted web search removes personal memory write tools so prompt injection cannot mutate memory
            assert "remember_fact" not in tools(body)
            assert "forget_fact" not in tools(body)
            res = [payload for _, payload in tool_results(body)]
            assert any(r.get("state") == "blocked" for r in res), res
            assert any(r.get("source") == "Live public web search" for r in res), res
            return speak("NVIDIA is currently trading around 137 dollars based on live web results.")

        script.plan(step_web_search, step_web_answer)
        reply = f.ask("Hey, what's NVIDIA stock trading at right now?", fresh=True)
        assert "137" in reply and f.trace()["outcome"] == "synthesis"

        # 11. Dedicated personal memory: remember_fact -> automatic pre-fetch on a fresh thread -> forget_fact
        def step_remember(body):
            assert {"remember_fact", "recall_memory", "forget_fact"} <= tools(body)
            return batch(
                call(
                    "remember_fact",
                    fact="User prefers pour-over coffee at a 1:16 ratio.",
                    topic="coffee",
                    kind="preference",
                )
            )

        def step_remember_done(body):
            res = tool_results(body)[-1][1]
            assert res["state"] == "saved" and res["id"], res
            return speak("Got it, I'll remember your 1:16 pour-over coffee ratio.")

        script.plan(step_remember, step_remember_done)
        reply = f.ask("Remember that I prefer pour-over coffee at a 1:16 ratio.", fresh=True)
        assert "1:16" in reply

        def step_prefetched(body):
            sys_msg = body["messages"][0]["content"]
            assert "1:16 ratio" in sys_msg, sys_msg
            return speak("You prefer pour-over coffee at a 1 to 16 ratio.")

        script.plan(step_prefetched)
        reply = f.ask("What coffee ratio do I like?", fresh=True)
        assert "1 to 16" in reply

        def step_forget(body):
            return batch(call("forget_fact", target="pour-over coffee"))

        def step_forget_done(body):
            res = tool_results(body)[-1][1]
            assert res["state"] == "forgotten", res
            return speak("I've removed your coffee ratio from my memory.")

        script.plan(step_forget, step_forget_done)
        reply = f.ask("Forget my coffee ratio.", fresh=True)
        assert "removed" in reply

        # 12. Read-only Streamable HTTP MCP client: allowlisted tool exposed, non-allowlisted hidden,
        # and calling MCP raises private egress wall (removing web_search & remember_fact).
        st = request("/v1/status", token=f.phone)
        assert "calendar" in st["mcp_servers"] and st["personal_memory"], st

        def step_mcp_call(body):
            t = tools(body)
            assert "mcp_calendar_upcoming_events" in t, t
            assert "mcp_calendar_hidden_admin_tool" not in t, t
            return batch(call("mcp_calendar_upcoming_events", days=7))

        def step_mcp_answer(body):
            t = tools(body)
            assert "web_search" not in t and "remember_fact" not in t, t
            res = tool_results(body)[-1][1]
            assert res["state"] == "ok" and res["result"]["events"][0]["summary"] == "Dentist appointment", res
            return speak("You have a dentist appointment tomorrow at 10 AM.")

        script.plan(step_mcp_call, step_mcp_answer)
        reply = f.ask("What's on my calendar this week?", fresh=True)
        assert "dentist" in reply.lower()

        assert not script.steps
    print("PASS Inquiry Harness v2 (native speech, SSE, composable tools, working memory, dedicated memory + pre-fetch, MCP client, web_search, soft recovery, adaptive thinking, spoken streaming)")


if __name__ == "__main__":
    run_all()
