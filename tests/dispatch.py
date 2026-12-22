"""Offline agent.v1 exercise. Run python3 tests/dispatch.py target/release/familiar."""

import base64
import hashlib
import http.server
import json
import os
import secrets
import shutil
import ssl
import struct
import sys
import tempfile
import threading
from pathlib import Path

from smoke import ENV, Stub, cli, configure_tls, daemon, request

TASK = "investigating the status of $FOOBAR"
MESSAGE = "Please check $FOOBAR: read only."
LAUNCH = f"Please start a new agent shell under the orchid tools-lab tab on lab, {TASK}"
SEND = f"Message existing agent garden-dev on hub saying {MESSAGE}"
PEER = "studio-node1"


class Connection(http.server.BaseHTTPRequestHandler):
    """One authenticated upgrade and one masked JSON request per connection."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def send_frame(self, value):
        body = json.dumps(value).encode()
        header = (
            bytes([len(body)])
            if len(body) < 126
            else struct.pack(">BH", 126, len(body))
        )
        self.wfile.write(b"\x81" + header + body)

    def receive_frame(self):
        opcode, size = self.rfile.read(2)
        assert opcode == 0x81 and size & 0x80
        size &= 0x7F
        assert size != 127
        if size == 126:
            size = int.from_bytes(self.rfile.read(2), "big")
        mask = self.rfile.read(4)
        data = self.rfile.read(size)
        assert len(data) == size
        return json.loads(bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def do_GET(self):
        self.connection.settimeout(4)
        self.close_connection = True
        assert self.path == "/v2"
        assert self.headers["Authorization"] in [
            "Bearer " + key
            for key in (self.server.token, self.server.existing, self.server.workspace)
        ]
        assert self.headers["Upgrade"].lower() == "websocket"
        assert self.headers["Sec-WebSocket-Protocol"] == "side2.v2"
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
        self.send_response(101)
        self.send_header("Connection", "Upgrade")
        self.send_header("Upgrade", "websocket")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.send_header("Sec-WebSocket-Protocol", "side2.v2")
        self.end_headers()
        self.send_frame(
            {
                "type": "welcome",
                "peer_id": "hub",
                "protocol": "side2.v2",
                "capabilities": ["agent.v1"],
                **getattr(self.server, "welcome", {}),
            }
        )
        if hasattr(self.server, "observe"):
            return self.server.observe(self)
        rpc = self.receive_frame()
        rid = rpc.pop("id")
        assert isinstance(rid, str) and rid.isdecimal() and rid not in self.server.ids
        self.server.ids.add(rid)
        if self.headers["Authorization"] == "Bearer " + self.server.workspace:
            reply = self.server.workspace_rpc(rpc)
        else:
            expected = self.server.existing if "host" not in rpc else self.server.token
            assert self.headers["Authorization"] == "Bearer " + expected
            reply = self.server.handle_rpc(rpc)
        if reply is not None:
            self.send_frame(
                {"type": "response", "id": rid, "ok": True, "payload": reply}
            )


def session(sid, name, *, owned=False, ready=True):
    return {
        "space_id": "3",
        "tab_id": "8",
        "session_id": sid,
        "session_ref": "private-ref." + sid,
        "name": name,
        "alive": True,
        "harness": "codex",
        "state": "idle" if ready else "working",
        "owned": owned,
        "can_message": ready,
        "prompt": "HIDDEN-PROMPT",
    }


class Side2(http.server.HTTPServer):
    def __init__(self):
        super().__init__(("127.0.0.1", 0), Connection)
        self.workspace = "s2t_" + secrets.token_urlsafe(32)
        self.steps = []
        self.existing = "s2t_" + secrets.token_urlsafe(32)
        self.token = "s2t_" + secrets.token_urlsafe(32)
        self.ids = set()
        self.writes = []
        self.queries = []
        self.receipts = {}
        self.local = [session("9", "garden-dev")]
        self.remote = []
        self.ready = True
        self.drop_reply = False
        self.failure = None

    def handle_error(self, request, client_address):
        # Surface fixture assertions even for intentionally lost replies.
        self.failure = sys.exc_info()[1]

    def workspace_rpc(self, rpc):
        assert rpc["host"] == PEER
        if rpc["type"] == "agent.snapshot":
            snapshot = self.handle_rpc(rpc)
            if self.steps:
                snapshot["spaces"].append({"space_id": "4", "name": "New Garden"})
            return snapshot
        self.steps.append(rpc["type"])
        if self.steps == ["space.create"]:
            assert rpc["name"] == "New Garden"
            return {"space_id": "4", "name": "New Garden"}
        assert self.steps == ["space.create", "terminal.create"]
        assert (
            rpc["argv"] == ["/opt/agents/claude", "--", TASK] and "command" not in rpc
        )
        return None  # Lost after a possible launch. Never resend or create a tab.

    def handle_rpc(self, rpc):
        op = rpc["type"]
        host = rpc.get("host", "hub")
        assert host == PEER or "host" not in rpc
        if op == "agent.snapshot":
            assert set(rpc) <= {"type", "host"}
            return {
                "host": host,
                "epoch": "42",
                "cursor": "0",
                "daemon_id": "8",
                "spaces": [{"space_id": "3", "name": "orchid"}],
                "tabs": [{"space_id": "3", "tab_id": "8", "title": "tools-lab"}],
                "profiles": [
                    {
                        "profile_id": "review",
                        "label": "Investigator",
                        "space_ids": ["3"],
                    }
                ],
                "sessions": self.local if host == "hub" else self.remote,
            }
        key = rpc["request_id"]
        if op == "agent.request.get":
            self.queries.append(rpc)
            return self.receipts[key]
        self.writes.append(rpc)
        assert key not in self.receipts and rpc["epoch"] == "42"
        if op == "agent.launch":
            assert host == PEER
            target = session(
                str(140 + len(self.remote)), "review", owned=True, ready=self.ready
            )
            self.remote.append(target)
            status = "launched"
        else:
            assert op == "agent.message"
            target = self.local[0] if host == "hub" else self.remote[-1]
            assert target["can_message"] and rpc["session_id"] == target["session_id"]
            assert rpc["session_ref"] == target["session_ref"]
            status = "submitted"
        self.receipts[key] = {
            "host": host,
            "request_id": key,
            "status": status,
            "session_id": target["session_id"],
            "session_ref": target["session_ref"],
        }
        if self.drop_reply:
            self.drop_reply = False
            return None
        return self.receipts[key]


def configure(folder, side, base):
    ENV["FAMILIAR_TOKEN_FILE"] = str(folder / "familiar.token")
    cli("init")
    configure_tls(folder, base)
    config = folder / "connectors"
    config.mkdir()
    ENV["FAMILIAR_CONNECTORS"] = str(config)
    (config / "dispatch.json").write_text(
        json.dumps(
            {
                "url": f"wss://127.0.0.1:{side.server_port}/v2",
                "host": "hub",
                "peers": {"lab": PEER},
                "defaults": {
                    "lab": {
                        "space": "orchid",
                        "tab": "tools-lab",
                        "profile": "review",
                        "restrict": {"space_id": "3", "tab_id": "8"},
                    }
                },
            }
        )
    )
    token = config / "dispatch.token"
    token.write_text(side.token)
    token.chmod(0o600)
    shutil.copy(ENV["FAMILIAR_TLS_CERT"], config / "dispatch-ca.pem")
    shutil.copy(config / "dispatch.json", config / "existing.json")
    shutil.copy(config / "dispatch-ca.pem", config / "existing-ca.pem")
    (config / "existing.token").write_text(side.existing)
    (config / "existing.token").chmod(0o600)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(ENV["FAMILIAR_TLS_CERT"], ENV["FAMILIAR_TLS_KEY"])
    side.socket = tls.wrap_socket(side.socket, server_side=True)
    guest = secrets.token_hex(32)
    devices = folder / "devices.json"
    devices.write_text(
        json.dumps([{"token": guest, "identity": {"id": "guest", "scopes": ["chat"]}}])
    )
    ENV["FAMILIAR_DEVICES_FILE"] = str(devices)
    return guest


def route(turn, verb="confirm"):
    return "/v1/actions/" + turn["action_id"] + "/" + verb


def check(folder, base, side, guest):
    turns = "/v1/turns"
    send = {"text": SEND}
    launch = {"text": LAUNCH, "request_id": "first-launch"}
    redactions = [
        "$FOOBAR",
        "private-ref.",
        "HIDDEN-PROMPT",
        side.token,
        side.existing,
        guest,
        Path(ENV["FAMILIAR_TOKEN_FILE"]).read_text().strip(),
    ]

    def assert_redacted(value):
        assert all(secret not in str(value) for secret in redactions)

    with daemon(base, folder):
        request(turns, launch, token=guest, code=403)
        workspace = {
            "text": "Start a new space tab and shell on Studio Node 1 to check $FOOBAR"
        }
        request(turns, workspace, token=guest, code=403)
        help_turn = request(turns, workspace)
        assert (
            "existing Side2 tab" in help_turn["text"] and "action_id" not in help_turn
        )
        assert_redacted(help_turn["text"])
        unknown = request(turns, {"text": "Create an agent on Studio Node Two"})
        assert "action_id" not in unknown and "host" in unknown["text"]
        assert not side.ids

        for hostname in ("Studio Node 1", "Studio Node One", "Studio Node Fun"):
            text = f"Can you please create a new agent on {hostname} to Check $FOOBAR!"
            proposal = request(turns, {"text": text})
            preview = proposal["action_preview"]
            assert (
                PEER in preview
                and hostname in preview
                and "orchid / tools-lab" in preview
            )
            assert preview.endswith("Check $FOOBAR!")
            assert ("close match" in proposal["text"]) == (
                hostname == "Studio Node Fun"
            )
            assert request(route(proposal, "cancel"), {})["state"] == "cancelled"
        assert not side.writes
        cancelled = request(turns, send)
        assert request(route(cancelled, "cancel"), {})["state"] == "cancelled"
        request(route(cancelled), {}, code=404)
        request(route(cancelled, "receipt"), code=404)

        side.local.append(session("10", "garden dev", ready=False))
        ambiguous = request(turns, send)
        assert "action_id" not in ambiguous and "several" in ambiguous["text"].lower()
        side.local.pop()
        stale = request(turns, {"text": SEND.replace("garden-dev", "garden deff")})
        assert "close match" in stale["text"]
        side.local[0]["session_ref"] = "private-ref.replaced"
        assert request(route(stale), {})["state"] == "failed"
        assert not side.writes

        draft = request(turns, launch)
        assert request(turns, launch) == draft
        preview = draft["action_preview"]
        assert (
            "Investigator" in preview
            and PEER in preview
            and "orchid / tools-lab" in preview
        )
        assert (
            TASK in preview
            and "private-ref." not in preview
            and "HIDDEN-PROMPT" not in preview
        )
        assert_redacted(draft["text"])
        request(route(draft), {"text": "replacement"}, code=422)
        assert not side.writes
        result = request(route(draft), {})
        assert_redacted(result)
        assert result["state"] == "submitted" and result["session_id"] == "140"
        aid = draft["action_id"]
        assert side.writes == [
            {
                "type": "agent.launch",
                "host": PEER,
                "epoch": "42",
                "space_id": "3",
                "tab_id": "8",
                "profile_id": "review",
                "request_id": "launch-" + aid,
            },
            {
                "type": "agent.message",
                "host": PEER,
                "epoch": "42",
                "session_id": "140",
                "session_ref": "private-ref.140",
                "text": TASK,
                "request_id": "message-" + aid,
            },
        ]
        request(route(draft), {}, code=404)
        assert "action_id" not in request(turns, launch)
        request(route(draft, "receipt"), token=guest, code=403)
        assert request(route(draft, "receipt")) == result
        assert len(side.writes) == 2

        # Recheck a fuzzy destination at confirmation. No task for an
        # unready shell, even with an older ready sibling.
        side.ready = False
        unready = request(
            turns,
            {
                "text": f"Spawn an agent on Studio Node Fun in Orkid tools lap using reveiw, {TASK}"
            },
        )
        assert "close match" in unready["text"] and PEER in unready["action_preview"]
        result = request(route(unready), {})
        assert result["state"] == "launched" and result["message_request_id"] is None
        assert len(side.writes) == 3 and side.writes[-1]["type"] == "agent.launch"

        message = request(turns, send)
        assert (
            MESSAGE in message["action_preview"]
            and "garden-dev" in message["action_preview"]
        )
        assert "private-ref." not in message["action_preview"]
        side.drop_reply = True
        lost = request(route(message), {})
        assert lost["state"] == "uncertain"
        key = "existing-" + message["action_id"]
        assert side.writes[3:] == [
            {
                "type": "agent.message",
                "epoch": "42",
                "session_id": "9",
                "session_ref": "private-ref.replaced",
                "text": MESSAGE,
                "request_id": key,
            }
        ]
        request(route(message), {}, code=404)
        assert not side.queries

    # A restart preserves the receipt ID. Reconcile once without replaying a write.
    with daemon(base, folder):
        request(route(message), {}, code=404)
        receipt = request(route(message, "receipt"))
        assert receipt["state"] == "submitted" and receipt["message_request_id"] == key
        assert request(route(message, "receipt")) == receipt
        assert side.queries == [{"type": "agent.request.get", "request_id": key}]
        assert len(side.writes) == 4
        assert_redacted(receipt)
        conversations = request("/v1/conversations")["conversations"]
        assert draft["conversation_id"] in {c["conversation_id"] for c in conversations}
        for item in conversations:
            history = request("/v1/conversations/" + item["conversation_id"])
            assert all(t["private"] for t in history["turns"])
            assert_redacted(history)
    # Workspace access is separate. An uncertain workspace step survives restart.
    config = folder / "connectors"
    (config / "workspace.json").write_text(
        json.dumps(
            {
                "hosts": {
                    PEER: {
                        "cwd": "/tmp/test",
                        "executables": {"claude": "/opt/agents/claude"},
                    }
                }
            }
        )
    )
    token = config / "workspace.token"
    token.write_text(side.workspace)
    token.chmod(0o600)
    dispatch_only = secrets.token_hex(32)
    devices = Path(ENV["FAMILIAR_DEVICES_FILE"])
    entries = json.loads(devices.read_text())
    entries.append(
        {
            "token": dispatch_only,
            "identity": {"id": "legacy", "scopes": ["chat", "dispatch"]},
        }
    )
    devices.write_text(json.dumps(entries))
    redactions.extend([side.workspace, dispatch_only])
    with daemon(base, folder):
        cmd = {
            "text": f"Create a space called New Garden on lab with a tab called Work and a Claude agent named Bloom, {TASK}",
            "request_id": "workspace-fault",
        }
        request(turns, cmd, token=guest, code=403)
        request(turns, cmd, token=dispatch_only, code=403)
        assert not request("/v1/status", token=dispatch_only)["workspace"]
        denied = request(turns, {"text": "Create an agy agent named Bloom on lab"})
        assert "action_id" not in denied
        plan = request(turns, cmd)
        assert request(turns, cmd) == plan and not side.steps
        request(route(plan), {}, token=guest, code=403)
        receipt = request(route(plan), {})
        assert receipt["state"] == "uncertain" and receipt["pending"] == "start agent"
        assert receipt["completed"] == ["create space"] and receipt["space_id"] == "4"
        assert_redacted(receipt)
        request(route(plan), {}, code=404)
    with daemon(base, folder):
        assert request(route(plan, "receipt")) == receipt
        assert "action_id" not in request(turns, cmd)
        assert side.steps == ["space.create", "terminal.create"]
    assert_redacted((folder / "history.db").read_bytes())
    assert not Stub.calls and not Stub.plans


def main():
    os.environ["no_proxy"] = ENV["NO_PROXY"] = ENV["no_proxy"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Side2() as side,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as model,
    ):
        folder = Path(tmp)
        base = f"http://127.0.0.1:{model.server_port}/v1"
        guest = configure(folder, side, base)
        for server in (side, model):
            threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(folder, base, side, guest)
        finally:
            side.shutdown()
            model.shutdown()
            if side.failure:
                raise side.failure
    print(
        "PASS authenticated WSS dispatch, confirmation, freshness, receipt recovery and privacy"
    )


if __name__ == "__main__":
    main()
