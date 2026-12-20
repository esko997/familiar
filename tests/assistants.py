"""Private persistent assistants over direct Side2 WSS, no external requests."""

import http.server
import json
import os
import shutil
import tempfile
import threading
from pathlib import Path

from smoke import ENV, Stub, daemon, request

from dispatch import Side2, configure

TURNS = "/v1/turns"


class Session(Side2):
    def __init__(self):
        super().__init__()
        self.entries = []
        self.lag = False

    def handle_rpc(self, rpc):
        if rpc["type"] == "transcript.subscribe":
            assert rpc["session_id"] == "9"
            tail = self.entries[:-3] if self.lag else self.entries
            self.lag = False
            return {"host": "hub", "session_id": "9", "entries": tail}
        value = super().handle_rpc(rpc)
        if rpc["type"] == "agent.message":
            self.lag = True
            self.entries.extend(
                [
                    {
                        "role": "user",
                        "uid": len(self.entries) + 1,
                        "markdown": rpc["text"],
                        "truncated_line": False,
                    },
                    {"role": "thinking", "status": "complete", "markdown": "do not expose"},
                    {
                        "role": "assistant",
                        "uid": len(self.entries) + 2,
                        "markdown": f"Private reply {len(self.writes)}.",
                        "status": "complete",
                        "truncated_line": False,
                    },
                ]
            )
        return value


def check(root, base, side, guest):
    cfg = root / "connectors"
    for suffix in [".token", "-ca.pem"]:
        shutil.copy(cfg / ("existing" + suffix), cfg / ("assistants" + suffix))
    (cfg / "assistants.json").write_text(
        json.dumps(
            {
                "url": f"wss://127.0.0.1:{side.server_port}/v2",
                "host": "hub",
                "epoch": "42",
                "space_id": "3",
                "sessions": {
                    "codex": {
                        "session_id": "9",
                        "session_ref": "private-ref.9",
                        "tab_id": "8",
                    }
                },
            }
        )
    )
    with daemon(base, root):
        assert request("/v1/status")["assistants"] == ["codex"]
        assert request("/v1/status", token=guest)["assistants"] == []
        test = {"text": "Ask Codex, How do blue lanterns work?", "request_id": "first"}
        request(TURNS, test, token=guest, code=403)
        start = request(TURNS, test)
        assert start["text"] == "Codex. Private reply 1.", start
        assert "Private reply" not in request(TURNS, test)["text"]
        assert (
            len(side.writes) == 1
            and side.writes[0]["text"] == "How do blue lanterns work?"
        )
        conv = start["conversation_id"]

        def ask(text):
            return request(TURNS, {"text": text, "conversation_id": conv})["text"]

        assert "Private reply 2" in ask(test["text"])
        assert "Talking to Codex" in ask("Talk to Codex")
        assert "Private reply 3" in ask("And green ones?")
        assert side.writes[-1]["text"] == "And green ones?"
        assert "isn't ready" in ask("Talk to Claude")
        assert "Talking to Codex" in ask("Talk to Codex")
        assert "back with Familiar" in ask("Back to Familiar.")
        assert "isn't set up" in ask("Ask Claude the same thing")
        side.local[0]["session_ref"] = "private-ref.replacement"
        assert "changed" in ask("Ask Codex, what about cats?")
        assert len(side.writes) == 3 and not Stub.calls
        history = str(request("/v1/conversations/" + conv))
        assert "blue lanterns" not in history and "Private reply" not in history
    assert not side.failure
    for f in root.glob("*.db*"):
        assert b"blue lanterns" not in f.read_bytes()


if __name__ == "__main__":
    os.environ["no_proxy"] = ENV["NO_PROXY"] = ENV["no_proxy"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Session() as side,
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
        "PASS pinned assistant, direct and persistent routing, lag, replays, privacy and grant checks"
    )
