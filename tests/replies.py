"""Offline Side2 replies, corrections and multi-watch using TLS fixtures."""

import http.server
import json
import os
import secrets
import shutil
import socketserver
import ssl
import tempfile
import threading
import time
from pathlib import Path

from conversation import Model, choose, setup
from smoke import ENV, Stub, daemon, listen, listen_fixture, request

from dispatch import Side2, route, session


class VoiceModel(Model):
    samples_size = 120000

    def do_POST(self):
        if self.path.startswith("/v1/audio/"):
            return Stub.do_POST(self)
        super().do_POST()


TURNS = "/v1/turns"
FULL = "Exact text. **No changes** — line two.\n" * 100
SENTINEL = "This private tool output must never reach any model."


class Reader(socketserver.ThreadingMixIn, Side2):
    daemon_threads = True
    changed = False
    reads = 0

    def observe(self, conn):
        read = conn.headers["Authorization"] == "Bearer " + self.existing
        subscribed = False
        while True:
            try:
                cmd = conn.receive_frame()
            except (ValueError, ConnectionError, TimeoutError):
                return
            rid = cmd.pop("id")
            if cmd["type"] == "agent.snapshot":
                payload = self.handle_rpc(cmd)
                payload["spaces"].append({"space_id": "4", "name": "green-house"})
                payload["tabs"].append(
                    {"space_id": "4", "tab_id": "7", "title": "pictures"}
                )
                if subscribed and self.changed:
                    payload = dict(payload, sessions=[session("9", "replacement")])
            elif cmd["type"] == "transcript.subscribe":
                sid = cmd["session_id"]
                assert sid in {"9", "12", "13"}
                assert read and cmd == {
                    "type": "transcript.subscribe",
                    "session_id": sid,
                    "limit": 4,
                }
                self.reads += 1
                subscribed = True
                payload = {
                    "host": "hub",
                    "session_id": sid,
                    "entries": [
                        {"role": "user", "markdown": "private question"},
                        {"role": "tool", "tool_result": SENTINEL},
                        {
                            "role": "assistant",
                            "markdown": FULL if sid == "9" else f"Reply from {sid}",
                            "status": "complete",
                            "truncated_line": False,
                        },
                    ],
                }
            else:
                assert not read and cmd["type"] == "agent.watch"
                payload = {
                    "host": "hub",
                    "cursor": "0",
                    "epoch": "42",
                    "daemon_id": "8",
                    "reset": False,
                    "more": False,
                    "events": [],
                }
            conn.send_frame(
                {"type": "response", "id": rid, "ok": True, "payload": payload}
            )
            if subscribed and cmd["type"] == "agent.snapshot":
                return


def tool(method, **kwargs):
    choose(method, **kwargs)
    return Model.result


def check(root, base, side, reader):
    guest = setup(root, base, side)
    publisher = secrets.token_hex(32)
    registry = root / "devices.json"
    devices = json.loads(registry.read_text())
    devices.append(
        {"token": publisher, "identity": {"id": "feed", "scopes": ["publish"]}}
    )
    registry.write_text(json.dumps(devices))
    cfg = root / "connectors"
    url = f"wss://127.0.0.1:{reader.server_port}/v2"
    (cfg / "observer.json").write_text(
        json.dumps({"url": url, "host": "hub", "use_agent_api": True})
    )
    (cfg / "replies.json").write_text(
        json.dumps({"hub": {"url": url, "peer_id": "hub"}})
    )
    for key, value in [("observer", reader.token), ("reply-hub", reader.existing)]:
        (cfg / (key + ".token")).write_text(value)
        (cfg / (key + ".token")).chmod(0o600)
        shutil.copy(ENV["FAMILIAR_TLS_CERT"], cfg / (key + "-ca.pem"))
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(ENV["FAMILIAR_TLS_CERT"], ENV["FAMILIAR_TLS_KEY"])
    reader.socket = tls.wrap_socket(reader.socket, server_side=True)
    reader.local.extend(
        [
            session("10", "Light", ready=False),
            session("11", "Sprout", ready=False),
            dict(session("12", "image1"), space_id="4", tab_id="7"),
            session("13", "image2"),
            session("14", "Twin"),
            session("15", "Twin"),
        ]
    )
    threading.Thread(target=reader.serve_forever, daemon=True).start()
    listen_fixture(root)
    with daemon(base, root):
        for _ in range(40):
            if request("/v1/agents/sessions")["fresh"]:
                break
            time.sleep(0.05)
        assert request("/v1/agents/sessions")["fresh"]
        Model.result = [
            tool("agent_reply", target="garden dev"),
            {"finish_reason": "stop", "message": {"content": "The lights are on."}},
        ]
        reply = request(TURNS, {"text": "What did Garden Dev say?"})
        assert reply["text"] == "From garden-dev. The lights are on.", reply
        assert reader.reads == 1 and "tools" not in Model.requests[-1]
        assert "No changes" in str(Model.requests[-1]) and SENTINEL not in str(
            Model.requests
        )
        choose("agent_reply", verbatim=True)
        follow = {
            "conversation_id": reply["conversation_id"],
            "text": "Read that verbatim.",
        }
        exact = request(TURNS, follow)
        assert exact["text"] == FULL
        assert "No changes" not in str(Model.requests[-1])
        assert "The lights are on" not in str(Model.requests[-1])
        assert "No changes" not in str(
            request("/v1/conversations/" + reply["conversation_id"])
        )
        assert "No changes" not in str(request(TURNS, {"text": "Read it verbatim."}))
        choose("agent_reply", target="garden dev", verbatim=True)
        assert "No changes" not in str(
            request(TURNS, {"text": "Read Garden Dev verbatim."}, token=guest)
        )
        assert reader.reads == 2
        reader.changed = True
        changed = request(TURNS, follow)
        assert "changed" in changed["text"] and "No changes" not in str(changed)
        reader.changed = False
        with listen("dialog") as (send, read):
            send({"voice": "am_fenrir", "streaming": True})
            assert read().startswith("A")
            segments = []
            size = 0
            while True:
                meta = read()
                if meta == "D":
                    break
                assert meta.startswith("L")
                line = json.loads(meta[1:])
                segments.append(line["text"])
                remaining = line["bytes"]
                while remaining:
                    audio = read()
                    assert isinstance(audio, bytes)
                    remaining -= len(audio)
                    size += len(audio)
            assert " ".join(" ".join(segments).split()) == " ".join(FULL.split())
            assert size > 2 * 1024 * 1024
        request(
            "/v1/agents",
            {
                "hosts": ["hub"],
                "offline": 0,
                "agents": [
                    {
                        "host": "hub",
                        "project": "green-house",
                        "task": "image1",
                        "state": "idle",
                        "needs_input": False,
                    },
                    {
                        "host": "hub",
                        "project": "orchid",
                        "task": "image2",
                        "state": "idle",
                        "needs_input": False,
                    },
                ],
            },
            method="PUT",
            token=publisher,
            code=204,
        )

        def follow_up(text):
            return request(
                TURNS, {"text": text, "conversation_id": reply["conversation_id"]}
            )["text"]

        def read_it():
            choose("agent_reply", verbatim=True)
            return follow_up("Read its reply verbatim.")

        # The exact session must travel with the answer, including when
        # the next turn contains no label and no trace of the last reply.
        choose("agent_reply", target="garden dev", verbatim=True)
        assert follow_up("What did Garden Dev say?") == FULL
        calls = len(Model.requests)
        assert "image1" in follow_up(
            "Can you please check on the green house image 1 agent please?"
        )
        assert len(Model.requests) == calls
        assert read_it() == "Reply from 12"

        for target, sid in [
            ("image two", "13"),
            ("image 1", "12"),
            ("image2", "13"),
            ("green house", "12"),
        ]:
            choose("agent_status", target=target)
            assert "image" in follow_up("Check in on " + target)
            assert read_it() == f"Reply from {sid}"

        for target in ["Twin", "image 3", "all"]:
            choose("agent_reply", target="image one", verbatim=True)
            assert follow_up("What did image one say?") == "Reply from 12"
            reads = reader.reads
            choose("agent_status", target=target)
            answer = follow_up("Check in on " + target)
            if target == "Twin":
                assert "2 matching" in answer
            assert "Which Side2 agent" in read_it()
            assert reader.reads == reads

        choose("agent_reply", target="image two", verbatim=True)
        assert follow_up("Read image two's reply") == "Reply from 13"
        choose("agent_reply", target="Twin")
        assert "Which Side2 agent" in follow_up("What did Twin say?")
        assert "Which Side2 agent" in read_it()
        choose("draft_launch", task="keep the lights on")
        missing = request(TURNS, {"text": "Start a new agent to keep the lights on."})
        assert "?" in missing["text"] and "action_id" not in missing
        choose("revise_draft", host="lab", tab="tools-lab", agent_type="claude")
        draft = request(
            TURNS,
            {
                "conversation_id": missing["conversation_id"],
                "text": "Tools lab on lab, use Claude",
            },
        )
        assert "keep the lights on" in draft["action_preview"] and draft["editable"]
        choose("revise_draft", name="Sherlock")
        edit = {
            "conversation_id": draft["conversation_id"],
            "revise_id": draft["action_id"],
            "text": "Call him Sherlock",
            "request_id": "edit",
        }
        request(TURNS, dict(edit, conversation_id=reply["conversation_id"]), code=404)
        revised = request(TURNS, edit)
        assert request(TURNS, edit) == revised
        assert all(
            word in revised["action_preview"]
            for word in ("Sherlock", "claude", "keep the lights on")
        )
        assert "keep the lights on" not in str(Model.requests[-1])
        request(route(draft), {}, code=404)
        request(TURNS, dict(edit, revise_id=revised["action_id"]), code=409)
        request(route(revised, "cancel"), {})
        assert not side.writes and not side.steps
        Model.result = [tool("find_agents"), tool("watch_agents", target="orchid")]
        group = request(
            TURNS,
            {
                "text": "Look up the running orchid workers and notify me as they finish."
            },
        )
        assert all(name in group["action_preview"] for name in ("Sprout", "Light"))
        assert "garden-dev" not in group["action_preview"]
        assert "private-ref" not in str(
            Model.requests[-1]
        ) and "public_lookup" not in str(Model.requests[-1])
        assert not request("/v1/watches")["watches"]
        assert len(request(route(group), {})["watch_ids"]) == 2
        request(route(group), {}, code=404)
        image = request(TURNS, {"text": "Draw a picture of a green fern"})
        assert image["action_id"] and not Stub.draws
        request(route(image, "cancel"), {})
    reader.shutdown()
    assert not reader.failure, reader.failure
    for path in root.glob("*.db*"):
        assert b"No changes" not in path.read_bytes()


if __name__ == "__main__":
    os.environ["no_proxy"] = ENV["NO_PROXY"] = ENV["no_proxy"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Side2() as side,
        Reader() as reader,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), VoiceModel) as model,
    ):
        for s in (side, model):
            threading.Thread(target=s.serve_forever, daemon=True).start()
        check(Path(tmp), f"http://127.0.0.1:{model.server_port}/v1", side, reader)
        side.shutdown()
        model.shutdown()
    print(
        "PASS transcript isolation, exact text, race rejection, scoped revisions, chained lookup and reviewed group watch"
    )
