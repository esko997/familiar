"""Offline integration test. Only uses the loopback interface and a temporary DB."""

import base64
import contextlib
import http.server
import io
import json
import os
import secrets
import select
import shutil
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import wave
from pathlib import Path
from typing import ClassVar

from picture_fixture import fixture_png

BIN = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/familiar").resolve()
ENV = {k: v for k, v in os.environ.items() if not k.startswith("FAMILIAR_")}


def cli(*args):
    return subprocess.check_output([BIN, *args], env=ENV, timeout=8)


def request(path, data=None, *, code=200, token=True, method=None, timeout=6):
    headers = {}
    if token:
        headers["Authorization"] = "Bearer " + (
            token
            if isinstance(token, str)
            else Path(ENV["FAMILIAR_TOKEN_FILE"]).read_text().strip()
        )
    if data is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    req = urllib.request.Request(
        ENV["FAMILIAR_URL"] + path, data, headers, method=method
    )
    ca = ENV.get("FAMILIAR_CA_CERT")
    ctx = ssl.create_default_context(cafile=ca) if ca else None
    try:
        response = urllib.request.urlopen(req, timeout=timeout, context=ctx)
    except urllib.error.HTTPError as err:
        response = err
    with response:
        body = response.read()
        assert response.status == code, (response.status, code, body[:160])
        if response.headers.get_content_type() == "application/json":
            return json.loads(body)
        return body


class Stub(http.server.BaseHTTPRequestHandler):
    draws: ClassVar[list] = []
    draw_gate = threading.Event()
    calls: ClassVar[list] = []
    voices: ClassVar[list] = []
    started = threading.Event()
    allow_tail = threading.Event()
    truncate_tail = False
    intro = "Honeybees dance to show other bees the way to a patch of flowers."
    tail = " They even tell their friends how far away it is."
    lines: ClassVar[list] = []
    queries: ClassVar[list] = []
    plans: ClassVar[list] = []

    def do_GET(self):
        assert "Authorization" not in self.headers
        url = urllib.parse.urlsplit(self.path)
        assert url.path == "/search"
        params = urllib.parse.parse_qs(url.query)
        assert params["format"] == ["json"]
        self.queries.append(params)
        query = params["q"][0]
        if query == "empty":
            hits = []
        elif query == "failure":
            return self.send_error(503, "private upstream details")
        elif query == "redirect":
            self.send_response(302)
            self.send_header("Location", "/search?q=redirected")
            self.end_headers()
            return
        else:
            hits = [
                {
                    "title": "A rover landed",
                    "url": "https://science.example/rover",
                    "metadata": "0m | Science Daily"
                    if query == "world news"
                    else "2h | Science Daily",
                    "content": "UNTRUSTED-SNIPPET",
                },
                {"url": "file:///bad", "title": "bad"},
                {
                    "title": "Old",
                    "url": "https://old.example/",
                    "publishedDate": "1998-01-01T00:00:00",
                },
            ]
        body = json.dumps({"results": hits}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass

    def do_POST(self):
        assert "Authorization" not in self.headers
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/sdapi/v1/txt2img":
            job = json.loads(data)
            assert (
                job["width"] == job["height"] == 512
                and job["steps"] == 8
                and not job["save_images"]
            )
            self.draws.append(job["prompt"])
            assert self.draw_gate.wait(10)
            png = fixture_png() if job["prompt"] != "malformed" else b"bad"
            body = json.dumps({"images": [base64.b64encode(png).decode()]}).encode()
        elif self.path == "/v1/audio/speech":
            self.voices.append(json.loads(data)["voice"])
            line = json.loads(data)["input"]
            self.lines.append(line)
            if line == self.intro:
                self.started.set()
            if line == "Speech fails":
                return self.send_error(500)
            assert json.loads(data)["response_format"] == "wav"
            buf = io.BytesIO()
            with wave.open(buf, "wb") as w:
                w.setparams((1, 2, 24000, 0, "NONE", "NONE"))
                w.writeframes(bytes(getattr(self, "samples_size", 400)))
            body = buf.getvalue()
        elif self.path == "/v1/audio/transcriptions":
            assert b"RIFF" in data and b'name="file"' in data
            body = b'{"text":"mock voice"}'
        else:
            assert self.path == "/v1/chat/completions"
            req = json.loads(data)
            messages = req["messages"]
            model = ENV.get("FAMILIAR_MODEL", "qwen4-35b-a3b-avalon")
            assert req["model"] == model
            muse = model == "muse-glimmer-1.5-30b"
            assert req["chat_template_kwargs"] == (
                {"reasoning_effort": "low"} if muse else {"enable_thinking": False}
            )
            if req.get("tool_choice") == "auto":
                assert messages[-1]["content"] == "mock voice"
                assert self.allow_tail.wait(5)
                body = json.dumps(
                    {
                        "choices": [
                            {
                                "finish_reason": "stop",
                                "message": {"content": "All clear."},
                            }
                        ]
                    }
                ).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            if "response_format" in req:
                assert req["max_tokens"] == (256 if muse else 112)
                assert req["response_format"]["json_schema"]["name"] == "web_search"
                assert (
                    len(messages) == 2 and "America/New_York" in messages[0]["content"]
                )
                self.plans.append(messages)
                text = messages[1]["content"]
                query = text.removeprefix("lookup ")
                plan = {
                    "action": "news" if text.startswith("lookup ") else "none",
                    "query": query,
                    "period": "day",
                }
                if text == "search a reference":
                    plan = {"action": "web", "query": "C++ & Rust", "period": "any"}
                result = "invalid" if text == "bad plan" else json.dumps(plan)
            else:
                self.calls.append(messages)
                text = messages[-1]["content"]
                if req.get("stream") and text in ("dance", "interrupted", "mock voice"):
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream; charset=utf-8")
                    self.end_headers()

                    def event(delta, finish=None):
                        data = json.dumps(
                            {"choices": [{"delta": delta, "finish_reason": finish}]}
                        )
                        self.wfile.write(f"data: {data}\n\n".encode())
                        self.wfile.flush()

                    event({"reasoning_content": "PRIVATE"})
                    if text == "interrupted":
                        event({"content": "Half a sentence"})
                        return
                    event({"content": self.intro + " "})
                    # The model withholds the rest until Kokoro starts.
                    if not (
                        self.allow_tail if text == "mock voice" else self.started
                    ).wait(timeout=3):
                        return
                    if text == "mock voice" and self.truncate_tail:
                        return
                    event({"content": self.tail.strip()}, "stop")
                    self.wfile.write(b"data: [DONE]\n\n")
                    return
                result = "Speech fails" if text == "mute" else "Test reply"
            if messages[-1]["content"] == "fail":
                return self.send_error(500, "provider private details")
            body = json.dumps(
                {
                    "choices": [
                        {
                            "message": {
                                "content": result,
                                "reasoning_content": "PRIVATE",
                            }
                        }
                    ]
                }
            ).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextlib.contextmanager
def daemon(base, folder):
    with subprocess.Popen(
        [
            BIN,
            "serve",
            "--cores3-ota",
            folder / "cores3.ota",
            "--database",
            folder / "history.db",
            "--llm",
            base,
            "--stt",
            base,
            "--tts",
            base,
            "--listen",
            "127.0.0.1:0",
        ],
        env=ENV,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        try:
            assert select.select([proc.stderr], [], [], 5)[0], "startup timeout"
            line = proc.stderr.readline()
            assert "listening on" in line, line
            ENV["FAMILIAR_URL"] = line.split()[-1]
            yield
        finally:
            proc.terminate()
            proc.wait(timeout=6)


def mcp_check(first, expected_png=None, *, expected_traces=None):
    with subprocess.Popen(
        [BIN, "mcp"], env=ENV, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as proc:

        def rpc(method, params, rid=None):
            body = {"jsonrpc": "2.0", "method": method, "params": params}
            if rid is not None:
                body["id"] = rid
            print(json.dumps(body), file=proc.stdin, flush=True)
            if rid is None:
                return
            assert select.select([proc.stdout], [], [], 6)[0], "MCP response timeout"
            msg = json.loads(proc.stdout.readline())
            assert msg["id"] == rid and "error" not in msg, msg
            return msg["result"]

        try:
            hello = rpc(
                "initialize",
                {
                    "protocolVersion": "2025-11-25",
                    "capabilities": {},
                    "clientInfo": {"name": "smoke", "version": "1"},
                },
                1,
            )
            assert hello["serverInfo"]["name"] == "familiar", hello
            rpc("notifications/initialized", {})
            names = {x["name"] for x in rpc("tools/list", {}, 2)["tools"]}
            assert names == {
                "familiar_ask",
                "familiar_confirm",
                "familiar_receipt",
                "familiar_recent",
                "familiar_cancel",
                "familiar_draw",
                "familiar_image",
                "familiar_images",
                "familiar_agents",
                "familiar_sessions",
                "familiar_watch",
                "familiar_watches",
                "familiar_ack",
                "familiar_unwatch",
                "familiar_status",
                "familiar_dashboard",
                "familiar_awareness_traces",
                "familiar_conversations",
                "familiar_history",
            }, names

            def tool(name, **args):
                out = rpc(
                    "tools/call", {"name": "familiar_" + name, "arguments": args}, 3
                )
                assert not out.get("isError"), out
                return out.get("structuredContent") or json.loads(
                    out["content"][0]["text"]
                )

            if expected_traces is not None:
                assert tool("awareness_traces") == expected_traces
                return
            if expected_png:
                replay = tool("draw", prompt="sunset", request_id="sunset")
                assert first == replay
                assert len(tool("images")["images"]) == 2
                reply = rpc(
                    "tools/call",
                    {
                        "name": "familiar_image",
                        "arguments": {"image_id": first["image_id"]},
                    },
                    4,
                )
                block = reply["content"][0]
                assert block["type"] == "image" and block["mimeType"] == "image/png"
                assert base64.b64decode(block["data"]) == expected_png
                return
            assert not tool("agents")["fresh"]
            assert not tool("sessions")["fresh"]
            assert tool("status")["name"] == "Familiar"
            assert len(tool("conversations")["conversations"]) == 1
            cid = first["conversation_id"]
            follow = tool("ask", text="And then?", conversation_id=cid)
            assert follow["conversation_id"] == cid
            assert len(tool("history", conversation_id=cid)["turns"]) == 2
            error = rpc(
                "tools/call",
                {
                    "name": "familiar_history",
                    "arguments": {"conversation_id": "../escape"},
                },
                4,
            )
            assert error.get("isError"), error
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)


def configure_tls(folder, base):
    cert = folder / "cert.pem"
    key = folder / "key.pem"
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-noenc",
            "-days",
            "1",
            "-subj",
            "/CN=Familiar",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-keyout",
            key,
            "-out",
            cert,
        ],
        check=True,
        stderr=subprocess.DEVNULL,
    )
    ENV.update(
        FAMILIAR_TLS_CERT=str(cert),
        FAMILIAR_TLS_KEY=str(key),
        FAMILIAR_CA_CERT=str(cert),
    )
    for invalid in (
        {"FAMILIAR_TLS_KEY": ""},
        {"FAMILIAR_TLS_CERT": ""},
        {"FAMILIAR_TLS_KEY": str(cert)},
    ):
        env = {k: v for k, v in (ENV | invalid).items() if v}
        assert subprocess.run(
            [
                BIN,
                "serve",
                "--listen",
                "127.0.0.1:0",
                "--llm",
                base,
                "--cores3-ota",
                folder / "cores3.ota",
                "--database",
                folder / "bad.db",
            ],
            env=env,
            stderr=subprocess.DEVNULL,
            check=False,
            timeout=4,
        ).returncode


def check_tls():
    url = ENV["FAMILIAR_URL"]
    assert url.startswith("https://")
    untrusted = ENV.copy()
    del untrusted["FAMILIAR_CA_CERT"]
    for env in (
        untrusted,
        ENV | {"FAMILIAR_URL": url.replace("127.0.0.1", "localhost")},
        ENV | {"FAMILIAR_URL": url.replace("https:", "http:")},
    ):
        result = subprocess.run(
            [BIN, "status"],
            env=env,
            capture_output=True,
            timeout=5,
            check=False,
        )
        assert result.returncode and not result.stdout
        if env["FAMILIAR_URL"].startswith("http:"):
            assert b"requires an HTTPS URL" in result.stderr


def check_search(base, folder):
    ENV["FAMILIAR_SEARXNG_URL"] = base.removesuffix("/v1") + "/search"
    ENV["FAMILIAR_TIMEZONE"] = "America/New_York"
    payload = {"text": "lookup space", "request_id": "news-replay"}
    with daemon(base, folder):
        status = request("/v1/status")
        assert status["search_configured"] and status["timezone"] == "America/New_York"
        for private in [
            "Don't search for cats",
            "my server status",
            "password abc",
            "host 127.0.0.1",
        ]:
            assert "sources" not in request("/v1/turns", {"text": private})
        request(
            "/v1/turns/spoken?voice=am_fenrir",
            {"text": "Tell me a story about a goblin."},
        )
        assert not Stub.plans
        for ordinary in ["hello", "bad plan"]:
            assert "sources" not in request("/v1/turns", {"text": ordinary})
        assert not Stub.queries
        reply = request("/v1/turns", payload)
        assert reply["text"] == "Test reply" and len(reply["sources"]) == 1
        assert reply["sources"][0]["publisher"] == "Science Daily"
        assert reply["sources"][0]["url"] == "https://science.example/rover"
        assert Stub.queries[-1]["time_range"] == ["day"]
        assert Stub.queries[-1]["categories"] == ["news"]
        assert Stub.queries[-1]["q"] == ["space"]
        assert "UNTRUSTED-SNIPPET" in Stub.calls[-1][-1]["content"]
        assert "UNTRUSTED-SNIPPET" not in Stub.calls[-1][0]["content"]
        history = request("/v1/conversations/" + reply["conversation_id"])["turns"][0]
        assert history["sources"] == reply[
            "sources"
        ] and "UNTRUSTED-SNIPPET" not in str(history)
        assert request("/v1/turns", payload) == reply and len(Stub.queries) == 1
        direct = request(
            "/v1/turns", {"text": "hello", "conversation_id": reply["conversation_id"]}
        )
        assert "sources" not in direct and "UNTRUSTED-SNIPPET" not in str(
            Stub.calls[-1]
        )
        assert "lookup space" not in str(Stub.plans[-1])
        assert "Science Daily" not in str(Stub.plans[-1])
        assert "Science Daily" in Stub.calls[-1][1]["content"]
        assert "A rover landed" in Stub.calls[-1][1]["content"]
        assert "science.example" not in str(Stub.calls[-1])
        assert "Familiar has a web search tool" in Stub.calls[-1][0]["content"]
        assert "No new lookup" in Stub.calls[-1][0]["content"]
        for followup in ("I don't know.", "What about that second story?"):
            request(
                "/v1/turns",
                {"text": followup, "conversation_id": reply["conversation_id"]},
            )
            assert "Science Daily" in Stub.calls[-1][1]["content"]
            assert "Science Daily" not in str(Stub.plans[-1])
            assert "No new lookup" in Stub.calls[-1][0]["content"]
        assert len(Stub.queries) == 1
        request("/v1/turns", {"text": "unrelated new conversation"})
        assert "Science Daily" not in str(Stub.calls[-1])
        assert "sources" in request("/v1/turns", {"text": "search a reference"})
        assert (
            Stub.queries[-1]["categories"] == ["general"]
            and "time_range" not in Stub.queries[-1]
        )
        assert Stub.queries[-1]["q"] == ["C++ & Rust"]
        count = len(Stub.calls)
        for query in ["empty", "failure", "redirect", "!other"]:
            failure = request("/v1/turns", {"text": "lookup " + query})
            assert "sources" not in failure and "private upstream details" not in str(
                failure
            )
        assert len(Stub.queries) == 5 and len(Stub.calls) == count
    with daemon(base, folder):
        assert request("/v1/turns", payload) == reply and len(Stub.queries) == 5
    del ENV["FAMILIAR_SEARXNG_URL"], ENV["FAMILIAR_TIMEZONE"]
    print(
        "PASS search decisions, privacy, freshness, attribution, replay and failure isolation"
    )


def check_spoken():
    path = "/v1/turns/spoken?voice=bf_emma"
    request(path, {"text": "dance"}, token=False, code=401)
    request("/v1/turns/spoken?voice=invalid", {"text": "dance"}, code=400)
    request(path, {"text": " "}, code=400)
    assert request("/v1/status")["spoken_turns"]
    Stub.started.clear()
    data = {"text": "dance", "request_id": "voice-1"}
    packet = request(path, data)
    count = int.from_bytes(packet[:4], "little")
    assert count % 4 == 0 and packet[4 + count :].startswith(b"RIFF")
    header = json.loads(packet[4 : 4 + count])
    assert header["opening_bytes"] == len(Stub.intro.encode())
    assert header["text"] == Stub.intro + Stub.tail
    assert Stub.voices[-1] == "bf_emma" and Stub.lines[-1] == Stub.intro
    assert all("PRIVATE" not in line for line in Stub.lines)
    calls = len(Stub.calls)
    assert request(path, data) == packet and len(Stub.calls) == calls
    request(path, {**data, "text": "different"}, code=409)
    thread = header["conversation_id"]
    request(path, {"text": "interrupted", "conversation_id": thread}, code=502)
    assert len(request("/v1/conversations/" + thread)["turns"]) == 1
    # A JSON-only backend and a failed speech provider retain the text.
    fallback = request(path, {"text": "mute", "conversation_id": thread})
    assert len(fallback) == 4 + int.from_bytes(fallback[:4], "little")
    assert json.loads(fallback[4:])["text"] == "Speech fails"
    assert len(request("/v1/conversations/" + thread)["turns"]) == 2
    print(
        "PASS overlap, authenticated spoken turns, replay, interrupted upstream and text fallback"
    )


def listen_fixture(folder):
    # Simulate a partial that must never be forwarded, and a failed GPU.
    speech = folder / "speech"
    for name in ["listen", "piper", "gpu"]:
        (speech / name).mkdir(parents=True)
    (speech / "gpu/worker").touch()
    helper = speech / "helper"
    helper.write_text("""#!/usr/bin/env python3
import sys
from pathlib import Path
while size := sys.stdin.buffer.read(4):
    frame = sys.stdin.buffer.read(int.from_bytes(size, 'little'))
    if sys.argv[1] == 'listen':
        result = b'SEARCH NOW'
    elif sys.argv[1] == 'voice':
        result = Path('voice.onnx').read_bytes().ljust(128, b' ')
    else:
        assert sys.argv[1] == 'piper' and Path.cwd().name == 'piper'
        result = bytes(128)
    sys.stdout.buffer.write(len(result).to_bytes(4,'little') + result)
    sys.stdout.buffer.flush()
""")
    helper.chmod(0o700)
    ENV["FAMILIAR_SPEECH_DIR"] = str(speech)
    return speech


@contextlib.contextmanager
def listen(path, *, frames=3, overflow=False):
    url = urllib.parse.urlsplit(ENV["FAMILIAR_URL"])
    token = Path(ENV["FAMILIAR_TOKEN_FILE"]).read_text().strip()
    auth = f"Authorization: Bearer {token}\r\n"
    headers = (
        "GET /v1/audio/listen HTTP/1.1\r\n"
        f"Host: {url.netloc}\r\n"
        "Connection: Upgrade\r\nUpgrade: websocket\r\n"
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        f"Sec-WebSocket-Version: 13\r\n{auth}\r\n"
    )
    sock = socket.create_connection((url.hostname, url.port), timeout=5)
    if url.scheme == "https":
        ctx = ssl.create_default_context(cafile=ENV["FAMILIAR_CA_CERT"])
        sock = ctx.wrap_socket(sock, server_hostname=url.hostname)
    with sock, sock.makefile("rb") as stream:
        sock.sendall(headers.replace("/listen ", f"/{path} ").encode())
        assert stream.readline().startswith(b"HTTP/1.1 101 ")
        while stream.readline().strip():
            pass

        def frame(op, body):
            n = len(body)
            header = (
                bytes([op, 128 + n])
                if n < 126
                else bytes([op, 254]) + n.to_bytes(2, "big")
            )
            mask = os.urandom(4)
            sock.sendall(
                header + mask + bytes(k ^ mask[i % 4] for i, k in enumerate(body))
            )

        frame(130, bytes(5120))
        assert stream.read(13) == b"\x81\x0bPsearch now"
        for _ in range(frames - 1):
            frame(130, bytes(5120))
        if overflow:
            frame(130, bytes(2))
            # One extra sample must close the socket without a final
            # transcript, a model call or a saved turn.
            assert not stream.read(1)
            yield None
            return
        frame(129, b"end")
        assert stream.read(13) == b"\x81\x0bFmock voice"

        def read():
            kind, size = stream.read(2)
            assert kind in (129, 130) and size <= 126
            if size == 126:
                size = int.from_bytes(stream.read(2), "big")
            assert size <= 8192
            payload = stream.read(size)
            assert len(payload) == size
            return payload if kind == 130 else payload.decode()

        yield lambda obj: frame(129, json.dumps(obj).encode()), read


def check_listen(base, folder):
    speech = listen_fixture(folder)
    dashboard = secrets.token_hex(32)
    config = folder / "dashboard.json"
    config.write_text(
        json.dumps(
            [{"token": dashboard, "identity": {"id": "view", "scopes": ["dashboard"]}}]
        )
    )
    ENV["FAMILIAR_DEVICES_FILE"] = str(config)
    (speech / "piper_joe").mkdir()
    with daemon(base, folder):
        voices = request("/v1/status")["voice_choices"]
        assert voices[-1] == "piper_lessac" and "piper_joe" not in voices
        request("/v1/audio/speech", {"text": "Hi", "voice": "piper_joe"}, code=400)
    extras = ["piper_alba", "piper_ryan", "piper_alan", "piper_joe"]
    for voice in extras:
        directory = speech / voice
        (directory / "espeak-ng-data").mkdir(parents=True)
        (directory / "tokens.txt").touch()
        (directory / "voice.onnx").write_bytes(voice.encode())
    with daemon(base, folder):
        assert request("/v1/status")["voice_choices"] == voices + extras
        for voice in [*extras, extras[0]]:
            audio = request("/v1/audio/speech", {"text": "Hi", "voice": voice})
            assert audio[44:].startswith(voice.encode())
        request("/v1/audio/speech", {"text": "Hi", "voice": "piper_../gpu"}, code=400)
        status = request("/v1/status")
        assert (
            status["live_captions"] and status["quick_voice"] and status["voice_dialog"]
        )
        response = request("/v1/audio/speech", {"text": "Hi", "voice": "piper_lessac"})
        with wave.open(io.BytesIO(response)) as wav:
            assert wav.getframerate() == 22050 and wav.readframes(1) == bytes(2)
        request("/v1/audio/listen", token=False, code=401)
        calls = len(Stub.calls), len(Stub.queries), len(Stub.plans)
        before = request("/v1/conversations")
        request("/v1/audio/dialog", token=False, code=401)

        with listen("listen"):
            pass
        # 375 packets of 160 ms each are a full minute on the board.
        with listen("listen", frames=375):
            pass
        with listen("dialog", frames=375, overflow=True):
            pass
        assert calls == (len(Stub.calls), len(Stub.queries), len(Stub.plans))
        assert before == request("/v1/conversations")
        Stub.allow_tail.clear()
        with listen("dialog") as (send, read):
            assert before == request("/v1/conversations")
            assert calls == (len(Stub.calls), len(Stub.queries), len(Stub.plans))
            send({"voice": "am_fenrir", "request_id": "dialog-fixture"})
            opening = read()
            assert opening.startswith("L")
            assert json.loads(opening[1:]) == {
                "text": Stub.intro,
                "rate": 24000,
                "bytes": 400,
            }
            assert read() == bytes(400)
            # No history until the model actually finishes.
            assert before == request("/v1/conversations")
            Stub.allow_tail.set()
            saved = read()
            assert saved.startswith("A")
            answer = json.loads(saved[1:])
            assert answer["text"] == Stub.intro + Stub.tail
            assert json.loads(read()[1:])["text"] == Stub.tail.strip()
            assert read() == bytes(400) and read() == "D"
        turns = request("/v1/conversations/" + answer["conversation_id"])["turns"]
        assert len(turns) == 1 and turns[0]["user"] == "mock voice"
        total = len(Stub.calls)
        for voice, pcm in [
            ("piper_lessac", bytes(128)),
            ("piper_joe", b"piper_joe".ljust(128, b" ")),
        ]:
            with listen("dialog") as (send, read):
                send({"voice": voice, "request_id": "dialog-fixture"})
                assert json.loads(read()[1:]) == answer
                for line in [Stub.intro, Stub.tail.strip()]:
                    assert json.loads(read()[1:]) == {
                        "text": line,
                        "rate": 22050,
                        "bytes": 128,
                    }
                    assert read() == pcm
                assert read() == "D"
        with listen("dialog") as (send, read):
            send({"voice": "unrecognized"})
            assert read() == "E"
        assert len(Stub.calls) == total
        # An opening is not a committed answer. Even after audible PCM,
        # an interrupted model stream must leave the conversation unchanged.
        Stub.allow_tail.clear()
        Stub.truncate_tail = True
        with listen("dialog") as (send, read):
            send({"voice": "am_puck", "conversation_id": answer["conversation_id"]})
            assert read().startswith("L") and read() == bytes(400)
            Stub.allow_tail.set()
            assert read() == "E"
        Stub.truncate_tail = False
        events = request("/v1/dashboard", token=dashboard)["events"]
        voice = next(e for e in events if e["voice"] == "piper_joe")
        assert voice["outcome"] == "ok" and voice["kind"] == "voice"
        assert (
            0
            <= voice["transcription_ms"]
            <= voice["first_audio_ms"]
            <= voice["duration_ms"]
        )
        assert voice["synthesis_ms"] >= 0
        assert "mock voice" not in str(events) and "dialog-fixture" not in str(events)
        assert (
            request("/v1/conversations/" + answer["conversation_id"])["turns"] == turns
        )
        print(
            "PASS dialog early PCM, commit, replay, tail, voice validation and interrupted generation"
        )
    ENV["FAMILIAR_CONVERSATIONAL"] = "true"
    with daemon(base, folder):
        count = Stub.lines.count("One moment.")
        for slow in (False, True, True):
            if slow:
                Stub.allow_tail.clear()
            with listen("dialog") as (send, read):
                send({"voice": "am_fenrir"})
                if slow:
                    # The provider cannot answer until we hear the cue.
                    assert json.loads(read()[1:])["text"] == "One moment."
                    assert read() == bytes(400)
                    Stub.allow_tail.set()
                meta = read()
                assert meta.startswith("A")
                reply = json.loads(meta[1:])
                assert reply["text"] == "All clear."
                assert json.loads(read()[1:])["text"] == reply["text"]
                assert read() == bytes(400) and read() == "D"
            event = request("/v1/dashboard", token=dashboard)["events"][0]
            assert event["kind"] == "voice"
            if slow:
                assert event["first_audio_ms"] == event["ack_ms"]
                assert event["ack_ms"] - event["transcription_ms"] >= 1100
                assert event["answer_audio_ms"] >= event["ack_ms"]
            else:
                assert event["ack_ms"] is None
                assert event["answer_audio_ms"] == event["first_audio_ms"]
            assert "One moment." not in str(
                request("/v1/conversations/" + reply["conversation_id"])
            )
        assert Stub.lines.count("One moment.") == count + 1
        print("PASS adaptive acknowledgement, clip reuse, history and answer timing")
    del ENV["FAMILIAR_CONVERSATIONAL"]
    del ENV["FAMILIAR_SPEECH_DIR"], ENV["FAMILIAR_DEVICES_FILE"]
    print("PASS live captions, auth, GPU fallback, zero side effects and fast speech")


def check_notes(folder, base):
    """Switchyard-shaped TLS fixture. Never contact a real notes store."""
    credential = "sy1_" + secrets.token_urlsafe(32)
    rows = {}
    writes = []

    class Notes(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, status, item):
            payload = json.dumps(item).encode()
            self.send_response(status)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def do_GET(self):
            assert self.headers["Authorization"] == "Bearer " + credential
            if self.path == "/api/notes":
                return self.reply(
                    200,
                    {
                        "notes": [
                            {k: v for k, v in r.items() if k != "content"}
                            for r in rows.values()
                        ]
                    },
                )
            return self.reply(200, rows[self.path.split("/")[-1]])

        def do_POST(self):
            assert self.headers["Authorization"] == "Bearer " + credential
            data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            item = data.get("slug", self.path.split("/")[-1])
            writes.append(item)
            if self.path == "/api/notes":
                assert item not in rows
                rows[item] = {
                    "id": item,
                    "content": data["content"],
                    "title": data["title"],
                    "revision": "r1",
                }
                return self.reply(201, rows[item])
            if data["expected_revision"] != rows[item]["revision"]:
                return self.reply(409, {})
            rows[item].update(content=data["content"], revision="r2")
            self.reply(200, rows[item])

    device, guest, desk = (secrets.token_hex(32) for _ in range(3))
    private = folder / "connectors"
    private.mkdir()
    config = folder / "notes-devices.json"
    config.write_text(
        json.dumps(
            [
                {
                    "identity": {"id": "recorder", "scopes": ["chat", "notes"]},
                    "token": device,
                },
                {"identity": {"id": "guest", "scopes": ["chat"]}, "token": guest},
                {"identity": {"id": "status", "scopes": ["dashboard"]}, "token": desk},
            ]
        )
    )
    ENV.update(FAMILIAR_DEVICES_FILE=str(config), FAMILIAR_CONNECTORS=str(private))
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Notes) as srv:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(ENV["FAMILIAR_TLS_CERT"], ENV["FAMILIAR_TLS_KEY"])
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        (private / "notes.origin").write_text(
            "https://127.0.0.1:" + str(srv.server_port)
        )
        (private / "notes.token").write_text(credential)
        shutil.copy(ENV["FAMILIAR_TLS_CERT"], private / "notes-ca.pem")
        phrase = "Please make a Switchyard note called Orchard saying Private apple dictation"
        create = {"text": phrase, "request_id": "apple"}
        path = "/v1/turns"

        def route(t, verb="confirm"):
            return "/v1/actions/" + t["action_id"] + "/" + verb

        calls = len(Stub.calls)
        with daemon(base, folder):
            assert request("/v1/status", token=device)["notes"]
            assert not request("/v1/status", token=guest)["notes"]
            request(path, create, token=guest, code=403)
            draft = request(path, create, token=device)
            assert "Private apple" in draft["action_preview"]
            assert request(path, create, token=device) == draft
            assert not writes
            request(route(draft), {}, token=True, code=404)
            request(route(draft), {}, token=desk, code=403)
            request(route(draft), {}, token=guest, code=403)
            request(route(draft), {"content": "replaced"}, token=device, code=422)
            out = request(route(draft), {}, token=device)
            assert out["state"] == "saved", out
            request(route(draft), {}, token=device, code=404)
            assert "action_id" not in request(path, create, token=device)
            item = out["note_id"]
            assert rows[item]["title"] == "Orchard" and len(writes) == 1
            append = {"text": "Append to the Switchyard note Orchard saying New fruit"}
            t = request(path, append)
            assert "Private apple" not in str(t)
            assert json.loads(cli("cancel", t["action_id"]))["state"] == "cancelled"
            request(route(t), {}, code=404)
            t = request(path, append)
            rows[item]["revision"] = "external"
            assert request(route(t), {})["state"] == "failed" and len(writes) == 1
            old = request(path, append)
            new = request(path, append)
            request(route(old), {}, code=404)
            assert json.loads(cli("confirm", new["action_id"]))["state"] == "saved"
            assert len(writes) == 2 and rows[item]["content"].count("New fruit") == 1
            assert "New fruit" not in str(
                request("/v1/conversations/" + new["conversation_id"])
            )
            assert "Private apple" not in str(request("/v1/dashboard", token=desk))
            rows["second"] = {**rows[item], "id": "second"}
            assert "action_id" not in request(path, append)
            assert len(Stub.calls) == calls
            pending = request(path, {"text": phrase})
        with daemon(base, folder):
            request(route(pending), {}, code=404)
            assert "action_id" not in request(path, create, token=device)
            assert len(writes) == 2
        srv.shutdown()
    assert b"Private apple" not in (folder / "history.db").read_bytes()
    del ENV["FAMILIAR_DEVICES_FILE"], ENV["FAMILIAR_CONNECTORS"]
    print(
        "PASS Notes TLS, preview, cancellation, replay, verification, conflicts, privacy and restart"
    )


def check_images(folder, base):
    device, viewer, other = (secrets.token_hex(32) for _ in range(3))
    file = folder / "draw.json"
    file.write_text(
        json.dumps(
            [
                {
                    "token": device,
                    "identity": {"id": "artist", "scopes": ["chat", "images"]},
                },
                {
                    "token": viewer,
                    "identity": {
                        "id": "gallery",
                        "scopes": ["dashboard"],
                        "images_for": ["artist"],
                    },
                },
                {"token": other, "identity": {"id": "visitor", "scopes": ["chat"]}},
            ]
        )
    )
    ENV["FAMILIAR_DEVICES_FILE"] = str(file)
    ENV["FAMILIAR_IMAGE_URL"] = base.removesuffix("/v1") + "/sdapi/v1/txt2img"
    images = "/v1/images"
    calls = len(Stub.calls)
    Stub.draws.clear()
    Stub.draw_gate.clear()
    with daemon(base, folder):
        assert request("/v1/status", token=device)["image_generation"]
        assert not request("/v1/status", token=other)["image_generation"]
        request(images, token=False, code=401)
        request(images, token=device, code=403)
        request(images, {"prompt": "cat"}, token=viewer, code=403)
        request(images, {"prompt": "<invalid>"}, code=400)
        request(images, {"prompt": "fox", "steps": 128}, code=422)
        ask = {"text": "Please draw me a picture of a tiny fox", "request_id": "fox"}
        request("/v1/turns", ask, token=other, code=403)
        first = request("/v1/turns", ask, token=device)
        assert first == request("/v1/turns", ask, token=device)
        image = images + "/" + first["image_id"]
        assert "fox" not in str(request(images, token=viewer))
        request(image, code=404)
        request(image + "/png", token=viewer, code=202)
        request(images + "/latest/preview", token=device, code=202)
        request(
            "/v1/dashboard/conversations/artist/" + first["conversation_id"],
            token=viewer,
            code=403,
        )
        second = json.loads(cli("draw", "sunset", "--request-id", "sunset"))
        assert (
            request(images, {"prompt": "sunset", "request_id": "sunset"}, code=202)
            == second
        )
        bad = request(images, {"prompt": "malformed"}, code=202)
        request(images, {"prompt": "too many"}, code=429)
        assert len(json.loads(cli("images"))["images"]) == 2
        Stub.draw_gate.set()
        for _ in range(100):
            if request(images + "/" + bad["image_id"])["state"] == "failed":
                break
            time.sleep(0.03)
        request(images + "/" + bad["image_id"] + "/png", code=502)
        assert Stub.draws == ["a tiny fox", "sunset", "malformed"]
        assert len(Stub.calls) == calls
        assert request(image, token=viewer)["state"] == "ready"
        assert len(request(images, token=viewer)["images"]) == 1
        assert not request("/v1/dashboard", token=viewer)["history_for"]
        png = request(image + "/png", token=viewer)
        assert png.startswith(b"\x89PNG") and b"sensitive" not in png
        preview = request(images + "/latest/preview", token=device)
        assert len(preview) == 115200 and preview[:2] == b"\xf8\x00"
        dest = folder / "sunset.png"
        cli("image", second["image_id"], "-o", dest)
        assert dest.read_bytes() == png
        mcp_check(second, png)
        assert len(Stub.draws) == 3
        request(images + "/" + second["image_id"] + "/png", token=viewer, code=404)
        request(image + "/preview", token=other, code=403)
        request(images + "/latest/preview", token=viewer, code=404)
        assert request(images + "/" + second["image_id"])["state"] == "ready"
    # Simulate a shutdown with unfinished work and fill the owner's quota.
    with sqlite3.connect(folder / "history.db") as conn:
        for i in range(25):
            key = "old-" + str(i)
            conn.execute(
                "INSERT INTO turns(thread,id,prompt,answer,starts_thread,owner) VALUES(?,?,'Draw a fish','queued',1,'owner')",
                (key, key),
            )
            if i < 23:
                conn.execute(
                    "INSERT INTO image_jobs(turn_id,state,png) VALUES(?,'ready',?)",
                    (key, png),
                )
            else:
                conn.execute(
                    "INSERT INTO image_jobs(turn_id,state) VALUES(?,?)",
                    (key, "queued" if i == 23 else "rendering"),
                )
    with daemon(base, folder):
        for old in ("old-23", "old-24"):
            assert request(images + "/" + old)["state"] == "failed"
        latest = request(images, {"prompt": "a star"}, code=202)
        for _ in range(100):
            if request(images + "/" + latest["image_id"])["state"] == "ready":
                break
            time.sleep(0.03)
        request(images + "/" + second["image_id"] + "/png", code=404)
        assert sum(j["state"] == "ready" for j in request(images)["images"]) == 24
        assert request(image + "/png", token=viewer) == png
        assert (
            request(images, {"prompt": "sunset", "request_id": "sunset"}, code=202)
            == second
        )
        assert Stub.draws == ["a tiny fox", "sunset", "malformed", "a star"]
    del ENV["FAMILIAR_IMAGE_URL"], ENV["FAMILIAR_DEVICES_FILE"]
    print(
        "PASS image queue, replay, validation, gallery permissions, device preview and metadata removal"
    )


def check_devices(folder, base, cid):
    file = folder / "devices.json"
    clients = {
        "speaker": ["chat", "history", "agents"],
        "other": ["chat", "history"],
        "viewer": ["agents"],
        "publisher": ["publish"],
        "desk": ["dashboard"],
        "operations": ["dashboard"],
    }
    tokens = {key: secrets.token_hex(32) for key in clients}

    def configure():
        file.write_text(
            json.dumps(
                [
                    {
                        "identity": {
                            "id": key,
                            "scopes": scopes,
                            "history_for": ["speaker"] if key == "desk" else [],
                        },
                        "token": tokens[key],
                    }
                    for key, scopes in clients.items()
                ]
            )
        )

    configure()
    ENV["FAMILIAR_DEVICES_FILE"] = str(file)
    ENV["FAMILIAR_TIMEZONE"] = "America/New_York"
    ENV["FAMILIAR_SEARXNG_URL"] = base.removesuffix("/v1") + "/search"
    agents = "/v1/agents"
    publisher = tokens["publisher"]
    speaker = tokens["speaker"]
    other = tokens["other"]
    viewer = tokens["viewer"]
    sample = {
        "hosts": ["workbench"],
        "offline": 1,
        "agents": [
            {
                "host": "workbench",
                "project": "Orchid",
                "task": "init",
                "state": "blocked",
                "needs_input": True,
            }
        ],
    }
    question = {"text": "Does anyone need me?", "request_id": "test-key"}
    with daemon(base, folder):
        assert request("/v1/status")["search_configured"]
        assert not request("/v1/status", token=speaker)["search_configured"]
        assert request(agents + "/attention") == b"unavailable"
        for tok in (True, speaker, viewer, other):
            request(agents, sample, token=tok, method="PUT", code=403)
        for path in (
            agents,
            agents + "/attention",
            agents + "/briefing",
            "/v1/conversations",
            "/v1/firmware/cores3",
            "/v1/audio/dialog",
            "/v1/status",
        ):
            request(path, token=publisher, code=403)
        request("/v1/turns", question, token=viewer, code=403)
        request("/v1/turns", question, token=publisher, code=403)
        request(agents, token=other, code=403)
        request(agents + "/attention", token=other, code=403)
        request(
            agents,
            sample | {"detail": "unsafe"},
            token=publisher,
            method="PUT",
            code=422,
        )
        bad = sample["agents"][0] | {"task": "/home/unsafe"}
        request(
            agents, sample | {"agents": [bad]}, token=publisher, method="PUT", code=400
        )
        request(agents, sample, token=publisher, method="PUT", code=204)
        assert request(agents + "/attention", token=speaker) == b"pending"
        assert "Orchid" in request(agents + "/briefing", token=viewer)["briefing"]
        assert json.loads(cli("agents"))["agents"] == sample["agents"]
        assert not request("/v1/conversations", token=speaker)["conversations"]
        request("/v1/conversations/" + cid, token=speaker, code=404)
        request(
            "/v1/turns", {"text": "hi", "conversation_id": cid}, token=speaker, code=404
        )
        count = len(Stub.calls), len(Stub.plans), len(Stub.queries)
        request("/v1/turns", question, token=other, code=403)
        answer = request("/v1/turns", question, token=speaker)
        assert "Orchid" in answer["text"]
        assert answer == request("/v1/turns", question, token=speaker)
        thread = answer["conversation_id"]
        path = "/v1/conversations/" + thread
        for token in (True, other):
            request(path, token=token, code=404)
        assert "Orchid" in str(request(path, token=speaker))
        # Dashboard credentials are independently scoped and read-only.
        dashboard = "/v1/dashboard"
        summaries = dashboard + "/conversations"
        desk = tokens["desk"]
        for tok in [True, viewer, speaker, other, publisher]:
            request(dashboard, token=tok, code=403)
            request(summaries, token=tok, code=403)
            request(summaries + "/speaker/" + thread, token=tok, code=403)
        for target in [path, "/v1/status", "/v1/firmware/cores3", "/v1/audio/dialog"]:
            request(target, token=desk, code=403)
        request("/v1/turns", question, token=desk, code=403)
        request("/v1/audio/speech", {"text": "hi"}, token=desk, code=403)
        request(agents, sample, token=desk, method="PUT", code=403)
        request(summaries, token=tokens["operations"], code=403)
        request(summaries + "/owner/" + cid, token=desk, code=403)
        request(summaries + "/speaker/" + cid, token=desk, code=404)
        info = request(dashboard, token=desk)
        assert info["database_ready"] and info["agents"]["fresh"]
        assert info["history_for"] == ["speaker"] and "speaker" in info["clients"]
        assert question["text"] not in str(info) and desk not in str(info)
        assert (
            info["events"][0]["kind"] == "chat"
            and info["events"][0]["http_status"] == 200
        )
        assert request(summaries, token=desk)["conversations"] == [
            {
                "owner": "speaker",
                "conversation_id": thread,
                "turns": 1,
                "preview": question["text"],
                "updated_at": request(path, token=speaker)["turns"][0]["created_at"],
            }
        ]
        assert "Orchid" in str(request(summaries + "/speaker/" + thread, token=desk))
        print(
            "PASS read-only dashboard, isolated history grants and content-free activity"
        )
        spoken = request(
            "/v1/turns/spoken?voice=af_heart",
            {"text": "How is the Orchid agent doing?"},
            token=speaker,
        )
        assert b"Orchid" in spoken
        assert count == (len(Stub.calls), len(Stub.plans), len(Stub.queries))
        request(
            "/v1/turns",
            {"text": "lookup space", "conversation_id": thread},
            token=speaker,
        )
        assert "Orchid" not in str(Stub.calls[-1])
        assert count[1:] == (len(Stub.plans), len(Stub.queries))
        count = len(Stub.calls), len(Stub.plans), len(Stub.queries)
        # A search-enabled client can widen the view, ask about past work,
        # then return to a specific agent without a planner or model call.
        active = sample["agents"][0] | {"state": "working", "needs_input": False}
        for state in ["working", "idle"]:
            request(
                agents,
                sample | {"agents": [active | {"state": state}]},
                token=publisher,
                method="PUT",
                code=204,
            )
        observed = request(agents, token=viewer)["recent"]
        assert observed["window_seconds"] == 1800
        assert observed["agents"][0]["task"] == "init"
        assert request(agents + "/attention") == b"clear"
        report = request(
            "/v1/turns", {"text": "What is the status of the Orchid init agent?"}
        )
        for text, expected in [
            ("Does it need my input?", "idle"),
            ("Why is it idle?", "can't see"),
            (
                "What have we been working on lately?",
                "last seen working",
            ),
            ("Which of our projects have been active lately in Side 2D?", "Orchid"),
            ("Which agents had activity lately?", "init"),
            ("What's going on with the Orchid agents?", "idle"),
        ]:
            report = request(
                "/v1/turns",
                {"text": text, "conversation_id": report["conversation_id"]},
            )
            assert expected in report["text"], report
        assert count == (len(Stub.calls), len(Stub.plans), len(Stub.queries))
        request(
            "/v1/turns",
            {
                "text": "What about the weather?",
                "conversation_id": report["conversation_id"],
            },
        )
        assert len(Stub.calls) > count[0] and len(Stub.plans) > count[1]
        assert "Orchid" not in str(Stub.calls[-1]) and "Orchid" not in str(
            Stub.plans[-1]
        )
        assert "Side2" in Stub.calls[-1][0]["content"]
        assert "Side2" not in str(Stub.plans[-1])
        request(
            agents, sample | {"agents": []}, method="PUT", token=publisher, code=204
        )
        assert request(agents + "/attention") == b"clear"
    clients["speaker"].remove("agents")
    configure()
    with daemon(base, folder):
        assert not request(agents)["fresh"]
        assert "Orchid" not in str(request(path, token=speaker))
        request("/v1/turns", question, token=speaker, code=403)
    del (
        ENV["FAMILIAR_DEVICES_FILE"],
        ENV["FAMILIAR_SEARXNG_URL"],
        ENV["FAMILIAR_TIMEZONE"],
    )
    print(
        "PASS device isolation, scoped search, status privacy, revocation and retry keys"
    )


def check(folder, base, *, tls):
    folder.mkdir()
    Stub.calls.clear()
    Stub.queries.clear()
    Stub.plans.clear()
    Stub.voices.clear()
    token = folder / "familiar.token"
    ENV["FAMILIAR_TOKEN_FILE"] = str(token)
    cli("init")
    assert token.stat().st_mode & 0o777 == 0o600
    assert subprocess.run(
        [BIN, "init"], check=False, env=ENV, stderr=subprocess.DEVNULL
    ).returncode
    if tls:
        configure_tls(folder, base)
    with daemon(base, folder):
        if tls:
            check_tls()
        for asset in ["/", "/dashboard.css", "/dashboard.js", "/orbit.svg", "/sky.svg"]:
            assert request(asset, token=False)
        request("/v1/dashboard", token=False, code=401)
        request("/v1/dashboard/conversations", token=False, code=401)
        request("/health", token=False)
        request("/ready", token=False)
        request("/v1/status", token=False, code=401)
        feed = "/v1/firmware/cores3"
        package = folder / "cores3.ota"
        for route in (feed, feed + "/image"):
            request(route, token=False, code=401)
            request(route, code=404)
        image = b"sample firmware"
        header = (b"FAM3OTA1" + bytes(4) + len(image).to_bytes(4, "big")).ljust(
            128, b"\0"
        )
        for bad in (
            b"",
            header + image[:-1],
            header + image + b"x",
            b"wrong" + header[5:] + image,
            header[:12] + b"\xff" * 4 + header[16:],
        ):
            package.write_bytes(bad)
            request(feed, code=502)
        package.write_bytes(header + image)
        assert request(feed) == header
        assert request(feed + "/image") == image
        request(feed, {}, code=405)
        package.unlink()
        request("/v1/turns", {"text": "ignored"}, token=False, code=401)
        request("/v1/turns", {"text": " "}, code=400)
        request("/v1/turns", {"text": "x" * 8193}, code=400)
        request("/v1/turns", {"text": "x" * 66000}, code=413)
        request(
            "/v1/turns",
            {
                "text": "missing",
                "conversation_id": "00000000-0000-0000-0000-000000000000",
            },
            code=404,
        )
        assert not Stub.calls
        first = json.loads(cli("ask", "Hello", "--request-id", "test-key"))
        assert first["text"] == "Test reply"
        payload = {"text": "Hello", "request_id": "test-key"}
        assert first == request("/v1/turns", payload)
        request("/v1/turns", dict(payload, text="other"), code=409)
        assert len(Stub.calls) == 1
        mcp_check(first)
        assert [m["content"] for m in Stub.calls[-1][1:]] == [
            "Hello",
            "Test reply",
            "And then?",
        ]
        cid = first["conversation_id"]
        error = request("/v1/turns", {"conversation_id": cid, "text": "fail"}, code=502)
        assert "private" not in str(error)
        history = request("/v1/conversations/" + cid)
        assert len(history["turns"]) == 2 and "PRIVATE" not in str(history)
        voices = ["af_heart", "bf_emma", "am_puck", "bm_fable", "am_fenrir"]
        assert request("/v1/status")["voice_choices"] == voices
        for voice in voices:
            data = {"text": "Hi", "voice": voice}
            assert request("/v1/audio/speech", data).startswith(b"RIFF")
        request("/v1/audio/speech", {"text": "Hi", "voice": "invalid"}, code=400)
        cli("speak", "Hi", "--voice", "am_puck", "-o", folder / "puck.wav")
        cli("speak", "Hi", "-o", folder / "out.wav")
        assert Stub.voices == [*voices, "am_puck", "af_heart"]
        assert json.loads(cli("transcribe", folder / "out.wav")) == {
            "text": "mock voice"
        }
    assert not Stub.plans and not Stub.queries
    # Cold migration rehearsal. Copy after stopping the sole writer.
    copy = folder / "copy"
    copy.mkdir()
    shutil.copy2(folder / "history.db", copy / "history.db")
    with daemon(base, copy):
        assert first == request("/v1/turns", payload)
        assert json.loads(cli("history", cid)) == history
        assert json.loads(cli("list"))["conversations"][0]["turns"] == 2
        check_spoken()
    ENV["FAMILIAR_MODEL"] = "muse-glimmer-1.5-30b"
    check_search(base, folder)
    check_listen(base, folder)
    del ENV["FAMILIAR_MODEL"]
    check_devices(folder, base, cid)
    check_images(folder, base)
    if tls:
        check_notes(folder, base)
    print(
        f"PASS ({'HTTPS' if tls else 'HTTP'}): auth, limits, retries, failure isolation, MCP/CLI/REST continuity, WAV, cold restore"
    )


if __name__ == "__main__":
    with (
        tempfile.TemporaryDirectory() as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as server,
    ):
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            base = f"http://127.0.0.1:{server.server_port}/v1"
            check(Path(tmp) / "http", base, tls=False)
            check(Path(tmp) / "https", base, tls=True)
        finally:
            server.shutdown()
