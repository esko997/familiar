"""Exercise automatic fleet discovery, work handoff and a short private trial.
All sessions, prompts and devices are synthetic. No live provider is used.
"""

import http.server
import json
import os
import sqlite3
import tempfile
import threading
import time
from pathlib import Path

from awareness import (
    AWARE,
    QUESTION,
    REPORT,
    Chat,
    Fleet,
    Worker,
    prompt,
    session,
    setup,
    wait_for,
)
from smoke import ENV, daemon, request


def check(root, base, side, selector):
    guest, phone, speaker = setup(root, base, side, selector)
    cfg = root / "connectors"
    observer = json.loads((cfg / "observer.json").read_text())
    del observer["peers"]
    observer["discover_peers"] = True
    (cfg / "observer.json").write_text(json.dumps(observer))
    (cfg / "awareness.token").write_text(side.existing)
    (cfg / "awareness.token").chmod(0o600)
    # No direct reply, question, or control grants. Every read must be routed.
    for name in ("replies", "prompts", "existing", "dispatch"):
        (cfg / (name + ".json")).unlink()
    until = int(time.time()) + 18
    (cfg / "awareness.json").write_text(
        json.dumps(
            {
                "fleet": True,
                "learn_preferences": True,
                "pilot_until": until,
                "summarizer": {"url": selector, "model": "fictional"},
            }
        )
    )
    side.routed = True
    side.prompts["hub"] = []
    side.peers["studio"] = [dict(session("2", "Tuba"), state="blocked", round_id="2")]
    side.prompts["studio"] = [prompt("studio", "2", "Which tuba?")]
    # The same daemon appears twice. Equal session IDs on distinct daemons
    # must both survive. The repeated daemon must produce one spoken entry.
    side.peers["twin"] = side.peers["stage"]
    side.daemons["twin"] = side.daemons["stage"]
    side.prompts["twin"] = side.prompts["stage"]

    def directory(offline=()):
        side.welcome = {
            "agent_hosts": [
                {"host": h, "connected": h not in offline, "supported": True}
                for h in side.peers
            ]
        }

    directory()
    Worker.gate.set()
    channels = {}

    def ask(text, who=phone):
        args = {"text": text}
        if who in channels:
            args.update(conversation_id=channels[who])
        r = request("/v1/turns", args, token=who)
        assert "action_id" not in r
        channels[who] = r["conversation_id"]
        print(text, "->", r["text"], flush=True)
        return r["text"]

    with daemon(base, root):
        request(AWARE, token=guest, code=403)
        wait_for(lambda: REPORT in str(request(AWARE)["updates"]))
        view = request(AWARE)
        assert view["pilot_until"] == until
        assert request("/v1/status", token=phone)["awareness_pilot_until"] == until
        assert request("/v1/status", token=guest)["awareness_pilot_until"] is None
        assert {t["host"] for t in view["threads"]} == {"stage", "studio"}, view
        assert len(view["threads"]) == 3 and all(
            t["mode"] == "quiet" for t in view["threads"]
        )
        assert not any(host == "twin" for host, _ in side.reads)
        # A previously open speaker conversation should follow the newest
        # work list, including after labels change and new peers connect.
        assert "Maps" in ask("What's the status of Maps?", speaker)
        answer = ask("Who needs me?")
        assert answer.count("Sound") == 1 and answer.index("Sound") < answer.index(
            "Tuba"
        )
        side.peers["studio"][0]["name"] = "Bass"
        side.peers["late"] = [
            dict(session("2", "Acorn"), state="blocked", round_id="2")
        ]
        side.daemons["late"] = "10"
        side.prompts["late"] = [
            dict(prompt("studio", "2", "A different request?"), daemon_id="10")
        ]
        directory()
        assert "Which tuba?" in ask("What did the second one want?", speaker)
        assert "Which tuba?" in ask("What did the 2nd one ask?", phone)
        assert "Acorn" in ask("Who needs my attention?", speaker)
        assert "A different request?" in ask("What did the first one ask?")
        side.prompts["late"][0]["options"].reverse()
        assert "new one" in ask("What did the first one ask?", speaker)
        directory(["late"])
        assert "couldn't reach late" in ask("Who's waiting on me?")
        side.failed.add("studio")
        assert "verify questions on studio" in ask("Who needs me?")
        side.failed.clear()
        directory(["stage", "studio", "twin", "late"])
        answer = ask("Who needs me?")
        assert (
            "can't verify" in answer
            and "stage" in answer
            and "didn't find" not in answer
        )
        directory()
        assert "short" in ask("I prefer short answers.")
        assert "brief" in ask("What do you remember about me?", speaker)
        assert not side.writes and not side.failure
        assert not Chat.requests
    trial = root / f"awareness-pilot-{until}.db"
    assert trial.is_file() and trial.stat().st_mode & 0o077 == 0

    def dump(p):
        with sqlite3.connect(p) as db:
            assert db.execute("pragma quick_check").fetchone()[0] == "ok"
            return " ".join(db.iterdump())

    original = dump(root / "history.db")
    private = dump(trial)
    assert "Private action" in original and "work_threads" not in original
    assert REPORT in private and REPORT not in original
    assert "familiar_preferences" not in original and "brief" in private
    assert not any(
        x in original + private
        for x in [QUESTION, "Which tuba?", "A different request?", "NEVER-USER"]
    )
    # A restart preserves the initial cutoff. At expiry the ordinary chat
    # stays available. A subsequent boot needs no credential or pilot file.
    with daemon(base, root):
        wait_for(lambda: len(request(AWARE)["threads"]) == 4)
        assert {r["host"] for r in request(AWARE)["threads"]} == {
            "stage",
            "studio",
            "late",
        }
        assert "brief" in ask("What are my preferences?", speaker)
        assert time.time() < until
        wait_for(
            lambda: not request("/v1/status", token=phone)["awareness"], seconds=20
        )
        request(AWARE, token=phone, code=403)
        assert "Test" in ask("Tell me a story.")
        assert "very brief" not in str(Chat.requests[-1])
        count = len(side.reads)
        side.cursor += 1
        side.peers["stage"][0]["round_id"] = "45"
        time.sleep(3.4)
        assert count == len(side.reads)
    (cfg / "awareness.token").unlink()
    trial.rename(root / "for-review.db")
    with daemon(base, root):
        assert not request("/v1/status", token=speaker)["awareness"]
        assert not trial.exists()
        assert "Test" in ask("Tell me another story.")
        assert "Tell me a story." in dump(root / "history.db")


if __name__ == "__main__":
    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as temp,
        Fleet() as side,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Chat) as chat,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Worker) as model,
    ):
        servers = [side, chat, model]
        for server in servers:
            threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(
                Path(temp),
                f"http://127.0.0.1:{chat.server_port}/v1",
                side,
                f"http://127.0.0.1:{model.server_port}/v1",
            )
        finally:
            for server in servers:
                server.shutdown()
            if side.failure:
                raise side.failure
    print(
        "PASS dynamic peers, duplicate routes, cross-device ordering, changed prompts, isolation, restart and expiry"
    )
