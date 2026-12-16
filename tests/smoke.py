"""Offline integration test. Only uses the loopback interface and a temporary DB."""

import contextlib
import http.server
import io
import json
import os
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.request
import wave
from pathlib import Path
from typing import ClassVar

BIN = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/familiar").resolve()
ENV = {k: v for k, v in os.environ.items() if not k.startswith("FAMILIAR_")}


def cli(*args):
    return subprocess.check_output([BIN, *args], env=ENV, timeout=8)


def request(path, data=None, *, code=200, token=True):
    headers = {}
    if token:
        headers["Authorization"] = (
            "Bearer " + Path(ENV["FAMILIAR_TOKEN_FILE"]).read_text().strip()
        )
    if data is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    req = urllib.request.Request(ENV["FAMILIAR_URL"] + path, data, headers)
    try:
        response = urllib.request.urlopen(req, timeout=6)
    except urllib.error.HTTPError as err:
        response = err
    with response:
        body = response.read()
        assert response.status == code, (response.status, code, body[:160])
        if response.headers.get_content_type() == "application/json":
            return json.loads(body)
        return body


class Stub(http.server.BaseHTTPRequestHandler):
    calls: ClassVar[list] = []

    def log_message(self, *args):
        pass

    def do_POST(self):
        assert "Authorization" not in self.headers
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/v1/audio/speech":
            assert json.loads(data)["response_format"] == "wav"
            buf = io.BytesIO()
            with wave.open(buf, "wb") as w:
                w.setparams((1, 2, 24000, 0, "NONE", "NONE"))
                w.writeframes(bytes(400))
            body = buf.getvalue()
        elif self.path == "/v1/audio/transcriptions":
            assert b"RIFF" in data and b'name="file"' in data
            body = b'{"text":"mock voice"}'
        else:
            assert self.path == "/v1/chat/completions"
            messages = json.loads(data)["messages"]
            self.calls.append(messages)
            if messages[-1]["content"] == "fail":
                return self.send_error(500, "provider private details")
            body = json.dumps(
                {
                    "choices": [
                        {
                            "message": {
                                "content": "Test reply",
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
            ENV["FAMILIAR_URL"] = "http://" + line.split()[-1]
            yield
        finally:
            proc.terminate()
            proc.wait(timeout=6)


def mcp_check(first):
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
                "familiar_status",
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


def check(folder, base):
    token = folder / "familiar.token"
    ENV["FAMILIAR_TOKEN_FILE"] = str(token)
    cli("init")
    assert token.stat().st_mode & 0o777 == 0o600
    assert subprocess.run(
        [BIN, "init"], check=False, env=ENV, stderr=subprocess.DEVNULL
    ).returncode
    with daemon(base, folder):
        request("/health", token=False)
        request("/ready", token=False)
        request("/v1/status", token=False, code=401)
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
        cli("speak", "Hi", "-o", folder / "out.wav")
        assert json.loads(cli("transcribe", folder / "out.wav")) == {
            "text": "mock voice"
        }
    # Cold migration rehearsal. Copy after stopping the sole writer.
    copy = folder / "copy"
    copy.mkdir()
    shutil.copy2(folder / "history.db", copy / "history.db")
    with daemon(base, copy):
        assert first == request("/v1/turns", payload)
        assert json.loads(cli("history", cid)) == history
        assert json.loads(cli("list"))["conversations"][0]["turns"] == 2
    print(
        "PASS: auth, limits, retries, failure isolation, MCP/CLI/REST continuity, WAV, cold restore"
    )


if __name__ == "__main__":
    with (
        tempfile.TemporaryDirectory() as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as server,
    ):
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(Path(tmp), f"http://127.0.0.1:{server.server_port}/v1")
        finally:
            server.shutdown()
