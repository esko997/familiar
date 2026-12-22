"""Exercise ordinary chat sharing without linking a phone to the owner."""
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
        speaker, phone, guest = [secrets.token_hex(32) for _ in range(3)]
        entries = [
            {"token": speaker, "identity": {
                "id": "speaker", "scopes": ["chat", "agents", "memory"],
                "link_owner": True, "recent_with": "phone",
            }},
            {"token": phone, "identity": {
                "id": "phone", "scopes": ["chat"], "recent_with": "speaker",
            }},
            {"token": guest, "identity": {"id": "guest", "scopes": ["chat"]}},
        ]
        devices.write_text(json.dumps(entries))
        resume = "Continue our last conversation"

        def ask(who, text, previous=None, code=200):
            data = {"text": text}
            if previous:
                data["conversation_id"] = previous["conversation_id"]
            return request("/v1/turns", data, token=who, code=code)

        with daemon(base, folder):
            status = request("/v1/status", token=phone)
            assert status["shared_recent"] and not status["linked"]
            assert not status["project_memory"]
            for path in ("/v1/recent", "/v1/conversations", "/v1/agents"):
                request(path, token=phone, code=403)
            ask(guest, resume, code=403)
            ask(True, "Tell me about blue topaz.")
            ask(guest, "Tell me about indigo ink.")
            ask(phone, "What is a green banana?")
            pending = ask(speaker, "Remember for project Orchid that the soil is damp.")
            request("/v1/actions/" + pending["action_id"] + "/confirm", {}, token=phone, code=403)
            ask(speaker, "How are my agents doing?")
            assert "banana" not in str(request("/v1/recent"))
            handoff = ask(speaker, resume)
            assert "green banana" in handoff["text"]
            ask(speaker, "How does fruit ripen?", handoff)
            assert "green banana" in str(Stub.calls[-1])
            # A third party cannot reconstruct a conversation via the speaker.
            assert "fruit ripen" not in str(request("/v1/recent"))
            ask(speaker, "Tell me about sea turtles.")
            ask(speaker, "How are my agents doing?")
            ask(True, "Tell me about rubies.")
            transfer = ask(phone, resume)
            assert "sea turtles" in transfer["text"]
            ask(phone, "Where do they swim?", transfer)
            prompt = str(Stub.calls[-1])
            assert "sea turtles" in prompt
            assert all(word not in prompt for word in (
                "rubies", "damp", "topaz", "indigo", "my agents", "banana"
            ))
            ask(phone, "What is a wave?")
            assert "turtles" not in str(Stub.calls[-1])
        # Withdrawal on either side breaks the link including live thread pointers.
        del entries[0]["identity"]["recent_with"]
        devices.write_text(json.dumps(entries))
        with daemon(base, folder):
            assert not request("/v1/status", token=phone)["shared_recent"]
            ask(phone, resume, code=403)
            ask(phone, "Are they fast?", transfer)
            assert "sea turtles" not in str(Stub.calls[-1])
            assert request("/v1/status", token=speaker)["linked"]
        entries[0]["identity"]["recent_with"] = "phone"
        devices.write_text(json.dumps(entries))
        with daemon(base, folder):
            for i in range(12):
                ask(phone, f"Tell me about shell {i}")
            assert "sea turtles" not in ask(phone, resume)["text"]
        with sqlite3.connect(folder / "history.db") as db:
            db.execute("UPDATE turns SET created=unixepoch()-86410")
        with daemon(base, folder):
            assert "couldn't find" in ask(speaker, resume)["text"]
        for entry in entries:
            entry["identity"].pop("recent_with", None)
        devices.write_text(json.dumps(entries))
        with daemon(base, folder):
            ask(phone, resume, code=403)
            assert request("/v1/status", token=speaker)["linked"]
        stub.shutdown()
    print("PASS phone and speaker recall, independent owner, revocation, expiry and legacy registry")


if __name__ == "__main__":
    main()
