"""Offline end-to-end test. Supply the Familiar binary and the Handbook MCP executable."""
import http.server
import json
import secrets
import shutil
import sys
import tempfile
import threading
from pathlib import Path

import smoke
from conversation import Model, choose


def check(root):
    # Isolate the two executables and configure only the public edition.
    smoke.BIN = Path(shutil.copy(smoke.BIN, root / "familiar"))
    shutil.copy(sys.argv[2], root / "lilac-handbook-mcp")
    limited, reader = secrets.token_hex(32), secrets.token_hex(32)
    devices = root / "devices.json"
    devices.write_text(json.dumps([
        {"token": limited, "identity": {"id": "limited", "scopes": ["chat"]}},
        {"token": reader, "identity": {"id": "reader", "scopes": ["chat", "search"]}},
    ]))
    smoke.ENV.update(FAMILIAR_CONNECTORS=str(root), FAMILIAR_DEVICES_FILE=str(devices),
                     FAMILIAR_TOKEN_FILE=str(root / "owner.token"))
    smoke.cli("init")
    edition = root / "handbook.json"
    edition.write_text(json.dumps({
        "schema": "generix-handbook-preview/2", "repos": {"generix": "abc1234"},
        "pages": [{"id": "boot", "title": "Boot", "aliases": ["lilac-spawn"],
                   "verification": "current", "lines": [
                       {"kind": "text", "layer": "user", "parts": ["The launch helper. " + "λ" * 500]},
                       {"kind": "text", "layer": "designer", "parts": ["Invisible detail"]}]}],
    }))

    def ask(text, **kw):
        return smoke.request("/v1/turns", {"text": text}, **kw)

    with smoke.daemon("http://127.0.0.1:1/v1", root):
        assert not smoke.request("/v1/status", token=limited)["handbook"]
        assert smoke.request("/v1/status", token=reader)["handbook"]
        ask("Handbook lilac-spawn", token=limited, code=403)
        turn = ask("Search the handbook for lilac-spawn.", token=reader)
        assert "launch helper" in turn["text"] and len(turn["text"]) < 365
        assert "Invisible" not in turn["text"] and not turn.get("action_id")
        assert "find" in ask("RTFM no-match")["text"]
        ask("Handbook " + "x" * 161, code=400)
        assert "launch helper" in ask("Generix Handbook lilac-spawn")["text"]
        history = str(smoke.request("/v1/conversations"))
        assert "launch helper" not in history and "lilac-spawn" not in history
        assert "launch helper" in ask("Handbook lilac spawn")["text"]

    smoke.ENV.update(FAMILIAR_CONVERSATIONAL="true", NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as model:
        threading.Thread(target=model.serve_forever, daemon=True).start()
        try:
            with smoke.daemon(f"http://127.0.0.1:{model.server_port}/v1", root):
                choose("handbook_search", query="lilac-spawn")
                spoken = ask("Which utility starts a LILAC child process?", token=reader)
                assert "launch helper" in spoken["text"] and not spoken.get("action_id")
                assert len(Model.requests) == 1
                names = [t["function"]["name"] for t in Model.requests[-1]["tools"]]
                assert "handbook_search" in names
                Model.result = {"message": {"content": "Hello"}, "finish_reason": "stop"}
                ask("What is your name?", token=limited)
                assert all(t["function"]["name"] != "handbook_search"
                           for t in Model.requests[-1].get("tools", []))
                assert "launch helper" not in str(Model.requests)
        finally:
            model.shutdown()

    with smoke.daemon("http://127.0.0.1:1/v1", root):
        if len(sys.argv) > 3:
            shutil.copy(sys.argv[3], edition)
            assert "lilac-hostd" in ask("Handbook lilac host d.")["text"]
            assert "lilac-ctl pkg" in ask("Handbook lilac control pkg pull.")["text"]
        edition.write_text("malformed")
        ask("Handbook lilac-spawn", code=503)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp))
    print("PASS Handbook MCP, search permission, answer bounds, private history and offline failure")
