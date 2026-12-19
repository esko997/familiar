"""Test explicit sharing, reviews and withdrawal using a loopback model."""

import http.server
import json
import secrets
import sqlite3
import tempfile
import threading
from pathlib import Path

from smoke import ENV, Stub, cli, daemon, request


def main():
    with (
        tempfile.TemporaryDirectory() as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub) as stub,
    ):
        folder = Path(tmp)
        base = f"http://127.0.0.1:{stub.server_port}/v1"
        threading.Thread(target=stub.serve_forever, daemon=True).start()
        devices = folder / "devices.json"
        ENV["FAMILIAR_TOKEN_FILE"] = str(folder / "owner.token")
        ENV["FAMILIAR_DEVICES_FILE"] = str(devices)
        cli("init")

        def device(name, paired):
            return {
                "token": secrets.token_hex(32),
                "identity": {
                    "id": name,
                    "scopes": ["chat", "agents", "memory"],
                    "link_owner": paired,
                },
            }

        entries = [device("speaker", True), device("alone", False)]
        paired, other = (e["token"] for e in entries)
        devices.write_text(json.dumps(entries))

        def ask(text, token=True, **kwargs):
            return request("/v1/turns", {"text": text, **kwargs}, token=token)

        def confirm(turn, token=True, code=200):
            return request(
                "/v1/actions/" + turn["action_id"] + "/confirm",
                {},
                token=token,
                code=code,
            )

        with daemon(base, folder):
            request("/v1/recent", token=other, code=403)
            request("/v1/conversations", token=paired, code=403)
            ask("Is cinnamon a spice?", other)
            ask("How tall is the tallest poplar?")
            ask("How are my agents doing?", paired)
            new = ask("Remember for project Orchid that the soil is damp.", paired)
            assert "soil is damp" in new["action_preview"]
            confirm(new, code=404)
            assert confirm(new, paired)["state"] == "saved"
            assert "soil is damp" in ask("What do you remember about Orchid?")["text"]
            assert (
                "soil is damp"
                not in ask("What do you remember about Orchid?", other)["text"]
            )
            handoff = ask("Save a handoff for Orchid saying Pick up the violet pot.")
            assert confirm(handoff)["state"] == "saved"
            assert "violet pot" in ask("Read the handoff for Orchid", paired)["text"]
            shared = request("/v1/recent", token=paired)
            assert shared == json.loads(cli("recent")) and len(shared["turns"]) == 2
            assert shared["turns"][0]["agent_status"]
            assert all(x not in str(shared) for x in ["damp", "violet", "cinnamon"])
            assert len(Stub.calls) == 2
            resume = ask("Continue our last conversation", paired)
            assert "tallest poplar" in resume["text"]
            follow = {"conversation_id": resume["conversation_id"]}
            ask("Does it need much rain?", paired, **follow)
            assert "tallest poplar" in str(Stub.calls[-1])
            assert not any(
                x in str(Stub.calls[-1])
                for x in ["damp", "violet", "cinnamon", "my agents doing"]
            )
            # New requests stay in a separate thread.
            ask("What is a pebble?", paired)
            assert "tallest poplar" not in str(Stub.calls[-1])
        with daemon(base, folder):
            assert "Orchid" in ask("List my saved projects", paired)["text"]
            assert "forgotten" == confirm(ask("Forget project Orchid"))["state"]
            assert (
                "damp" not in ask("What do you remember about Orchid?", paired)["text"]
            )
            for i in range(14):
                ask(f"Write about leaf {i}")
            assert len(request("/v1/recent", token=paired)["turns"]) == 12
            ask("Any more?", paired, **follow)
            assert "tallest poplar" not in str(Stub.calls[-1])
            resume = ask("Pick up where we left off", paired)
            assert "leaf 13" in resume["text"]
        entries[0]["identity"]["link_owner"] = False
        devices.write_text(json.dumps(entries))
        with daemon(base, folder):
            request("/v1/recent", token=paired, code=403)
            request("/v1/recent", code=403)
            ask("What color?", paired, conversation_id=resume["conversation_id"])
            assert "leaf 13" not in str(Stub.calls[-1])
        entries[0]["identity"]["link_owner"] = True
        devices.write_text(json.dumps(entries))
        with sqlite3.connect(folder / "history.db") as db:
            db.execute("UPDATE turns SET created=unixepoch()-86410")
        with daemon(base, folder):
            assert request("/v1/recent", token=paired)["turns"] == []
        stub.shutdown()
    print(
        "PASS linked recent conversations, resumption, project memory, cross-device review denial, revocation and expiration"
    )


if __name__ == "__main__":
    main()
