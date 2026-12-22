"""Disposable HTTPS Familiar, TLS SIDE2 peers and fake chat, news, speech and digest servers."""

import http.server
import io
import json
import os
import secrets
import shutil
import socketserver
import sqlite3
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import ClassVar

from smoke import ENV, Stub, cli, daemon, request

from dispatch import Side2, configure, session

AWARE = "/v1/awareness"
QUESTION = "Should the demo use the original recording or the quieter take?"
REPLACEMENT = "When should the show begin?"
REPORT = "I am testing offline directions in the park."
DECISION = "Decision [voice]: Use a single narrator."
BLOCKER = "Open [art]: We need the cover illustration."
DO_NOT_COPY = [
    "NEVER-USER",
    "NEVER-TOOL",
    "NEVER-THINKING",
    "NEVER-SYSTEM",
    "NEVER-SECRET",
    "HIDDEN-PROMPT",
]


def prompt(host="stage", sid="2", body=QUESTION):
    return {
        "daemon_id": "8" if host == "stage" else "9",
        "session_id": sid,
        "prompt_epoch": "33",
        "prompt_id": "30",
        "question": body,
        "options": ["Original", "Quiet"],
    }


def entry(text):
    return {
        "role": "assistant",
        "status": "complete",
        "truncated_line": False,
        "markdown": text,
    }


class Fleet(socketserver.ThreadingMixIn, Side2):
    daemon_threads = True

    def __init__(self):
        super().__init__()
        self.cursor = 1
        self.titles = ("Maps", "Sound")
        self.boundaries = {}
        self.routed = False
        self.peers = {
            "hub": [],
            "stage": [
                dict(session("1", "Maps", ready=False), round_id="1"),
                dict(
                    session("2", "Sound", ready=False),
                    state="blocked",
                    tab_id="9",
                    round_id="2",
                ),
            ],
            "studio": [],
        }
        self.prompts = {"stage": [prompt()], "studio": []}
        self.reports = {
            "1": [
                entry(f"{REPORT}\n{DECISION}\n{BLOCKER}\nThe password is NEVER-SECRET.")
            ]
        }
        self.failed = set()
        self.activity_down = set()
        self.reads = []
        self.daemons = {"hub": "7", "stage": "8", "studio": "9"}

    def observe(self, conn):
        auth = conn.headers["Authorization"][7:]
        routed = self.routed and auth == self.existing
        direct = (
            None
            if routed
            else {self.existing: "stage", self.workspace: "studio"}.get(auth)
        )
        while True:
            try:
                cmd = conn.receive_frame()
            except (ValueError, ConnectionError, TimeoutError):
                return
            rid = cmd.pop("id")
            who = direct or cmd.get("host", "hub")
            if routed:
                assert cmd.pop("host", "hub") == who
            if who in (self.failed if direct or routed else self.activity_down):
                conn.send_frame(
                    {
                        "type": "response",
                        "id": rid,
                        "ok": False,
                        "error": {"code": "not_ready"},
                    }
                )
                return
            daemon_id = self.daemons[who]
            if cmd["type"] == "agent.snapshot":
                payload = dict(
                    self.handle_rpc({"type": "agent.snapshot"}),
                    cursor=str(self.cursor),
                    daemon_id=daemon_id,
                    sessions=self.peers[who],
                    host="hub" if direct else who,
                    tabs=[
                        {"space_id": "3", "tab_id": "8", "title": self.titles[0]},
                        {"space_id": "3", "tab_id": "9", "title": self.titles[1]},
                    ],
                )
            elif cmd["type"] == "prompt.list":
                assert (direct or routed) and cmd == {"type": "prompt.list"}
                payload = {"prompts": self.prompts[who]}
                if routed:
                    payload["host"] = who
            elif cmd["type"] == "transcript.subscribe":
                assert (
                    (direct or routed)
                    and cmd["limit"] == 24
                    and set(cmd) == {"type", "limit", "session_id"}
                )
                sid = cmd["session_id"]
                self.reads.append((who, sid))
                payload = {
                    "host": who if routed else "hub",
                    "session_id": sid,
                    "entries": [
                        entry("A report about the previous task."),
                        {
                            "role": "user",
                            "markdown": self.boundaries.get(sid, "NEVER-USER"),
                        },
                        {"role": "system", "markdown": "NEVER-SYSTEM"},
                        {"role": "tool", "tool_result": "NEVER-TOOL"},
                        {"role": "thinking", "markdown": "NEVER-THINKING"},
                        *self.reports.get(sid, []),
                    ],
                }
            elif cmd["type"] == "agent.watch":
                events = []
                if int(cmd["after"]) < self.cursor:
                    events.append({"kind": "updated", "cursor": str(self.cursor)})
                payload = {
                    "host": who,
                    "epoch": "42",
                    "daemon_id": daemon_id,
                    "cursor": str(self.cursor),
                    "reset": False,
                    "more": False,
                    "events": events,
                }
            else:
                self.writes.append(cmd)
                raise AssertionError(cmd["type"])
            conn.send_frame(
                {"type": "response", "id": rid, "ok": True, "payload": payload}
            )


class Chat(Stub):
    requests: ClassVar[list] = []
    tool: ClassVar[dict | None] = None
    speaking = threading.Event()
    resume = threading.Event()

    def do_GET(self):
        if self.path.split("?", 1)[0] != "/search":
            return self.send_error(404)
        return super().do_GET()

    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        self.rfile = io.BytesIO(raw)
        if (
            self.path == "/v1/audio/speech"
            and json.loads(raw)["input"] == "Hold this sentence."
        ):
            self.speaking.set()
            assert self.resume.wait(12)
        if self.path == "/v1/chat/completions":
            data = json.loads(raw)
            self.requests.append(data)
            if "tools" in data:
                choice = {
                    "finish_reason": "stop",
                    "message": {"content": "Test conversation"},
                }
                if self.tool is not None:
                    assert "work_digest" in [
                        t["function"]["name"] for t in data["tools"]
                    ]
                    call = {
                        "id": "fixture",
                        "type": "function",
                        "function": {
                            "name": "work_digest",
                            "arguments": json.dumps(self.tool),
                        },
                    }
                    choice = {
                        "finish_reason": "tool_calls",
                        "message": {
                            "content": "Invented response",
                            "tool_calls": [call],
                        },
                    }
                    Chat.tool = None
                body = json.dumps({"choices": [choice]}).encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
        return super().do_POST()


class Worker(Stub):
    requests: ClassVar[list] = []
    started = threading.Event()
    gate = threading.Event()
    broken = False
    model = "fictional"

    def do_GET(self):
        if self.path != "/v1/models":
            return self.send_error(405)
        assert "Authorization" not in self.headers
        data = json.dumps({"data": [{"id": self.model}]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        assert (
            self.path == "/v1/chat/completions" and "Authorization" not in self.headers
        )
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(req)
        assert (
            "tools" not in req
            and req["response_format"]["json_schema"]["name"] == "label_evidence"
        )
        lines = json.loads(req["messages"][-1]["content"])
        broken = self.broken
        self.started.set()
        assert self.gate.wait(10)
        labels = [
            "choice"
            if s.startswith("Decision")
            else "waiting"
            if s.startswith("Open")
            else "work"
            for s in lines
        ]
        result = {"labels": labels} if not broken else {"text": "INVENTED-UPDATE"}
        body = json.dumps(
            {
                "choices": [
                    {
                        "finish_reason": "stop",
                        "message": {"content": json.dumps(result)},
                    }
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def setup(root, base, side, worker):
    guest = configure(root, side, base)
    cfg = root / "connectors"
    url = f"wss://127.0.0.1:{side.server_port}/v2"
    (cfg / "observer.json").write_text(
        json.dumps(
            {
                "url": url,
                "host": "hub",
                "use_agent_api": True,
                "peers": {"stage": "stage", "studio": "studio"},
            }
        )
    )
    (cfg / "observer.token").write_text(side.token)
    (cfg / "observer.token").chmod(0o600)
    shutil.copy(ENV["FAMILIAR_TLS_CERT"], cfg / "observer-ca.pem")
    for suffix, name in [("reply", "replies"), ("prompt", "prompts")]:
        hosts = {}
        for host, key in [("stage", side.existing), ("studio", side.workspace)]:
            hosts[host] = {"url": url, "peer_id": "hub"}
            token = cfg / f"{suffix}-{host}.token"
            token.write_text(key)
            token.chmod(0o600)
            shutil.copy(ENV["FAMILIAR_TLS_CERT"], cfg / f"{suffix}-{host}-ca.pem")
        (cfg / (name + ".json")).write_text(json.dumps(hosts))
    (cfg / "awareness.json").write_text(
        json.dumps(
            {
                "hosts": ["stage", "studio"],
                "learn_preferences": True,
                "summarizer": {"url": worker, "model": "fictional"},
            }
        )
    )
    registry = root / "devices.json"
    phone, speaker = secrets.token_hex(32), secrets.token_hex(32)
    devices = json.loads(registry.read_text()) + [
        {
            "token": phone,
            "identity": {
                "id": "fold",
                "scopes": ["chat", "search", "awareness"],
                "recent_with": "speaker",
            },
        },
        {
            "token": speaker,
            "identity": {
                "id": "speaker",
                "scopes": [
                    "chat",
                    "search",
                    "memory",
                    "questions",
                    "agents",
                    "awareness",
                ],
                "link_owner": True,
                "recent_with": "fold",
            },
        },
    ]
    registry.write_text(json.dumps(devices))
    ENV.update(
        FAMILIAR_CONVERSATIONAL="true",
        FAMILIAR_SEARXNG_URL=base.removesuffix("/v1") + "/search",
        FAMILIAR_TIMEZONE="America/New_York",
    )
    return guest, phone, speaker


def wait_for(check, seconds=8):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        result = check()
        if result:
            return result
        time.sleep(0.08)
    raise AssertionError(f"timeout waiting for {check!r}")


def check(root, base, side, worker):
    guest, phone, speaker = setup(root, base, side, worker)
    threads = {}

    def ask(text, token=phone, *, new=False, code=200, req=None):
        args = {"text": text}
        if token in threads and not new:
            args["conversation_id"] = threads[token]
        if req:
            args["request_id"] = req
        before = time.monotonic()
        out = request("/v1/turns", args, token=token, code=code)
        if code != 200:
            return
        threads[token] = out["conversation_id"]
        print(
            f"{round((time.monotonic() - before) * 1000):4} ms | {text} => {out['text']}",
            flush=True,
        )
        assert "action_id" not in out
        return out["text"]

    with daemon(base, root):
        request(AWARE, token=guest, code=403)
        for path in ("/v1/recent", "/v1/agents", "/v1/conversations", "/v1/watches"):
            request(path, token=phone, code=403)
        assert not request("/v1/status", token=guest)["awareness"]
        assert request("/v1/status", token=phone)["awareness"]
        assert Worker.started.wait(6), (side.failure, side.reads, request(AWARE))
        try:
            # A slow summary request must not hold the single conversation slot.
            reply = ask("What's everybody working on?")
            assert (
                "Maps is active" in reply
                and "progress update" in reply
                and "Sound" in reply
            )
            assert "offline directions" not in reply and not Chat.requests
        finally:
            Worker.gate.set()
        wait_for(lambda: len(request(AWARE)["updates"]) == 3)
        overview = ask("What’s everybody working on?")
        assert REPORT in overview and QUESTION not in overview
        assert "Sound" in ask("Who needs me?")
        assert "Sound" in ask("Where were we?", speaker, new=True)
        assert QUESTION in ask("What was the question?", speaker)
        assert "1. Original 2. Quiet" in ask("What are the choices?", speaker)
        assert "SIDE2" in ask("How do you know?", speaker)
        assert "Test reply" in ask(
            "Can you give me some info on news stories from this week?", speaker
        )
        assert "science.example" in ask("How do you know?", speaker)
        assert QUESTION in ask("Back to Sound. What did they ask?", speaker)
        assert "Sound" in ask("How do you know?", speaker)
        assert len(Chat.queries) == 1 and Chat.queries[0]["q"] == ["world news"]
        # Actual voice transport, including redaction on a repeated request.
        voice = {
            "text": "Who needs me?",
            "conversation_id": threads[speaker],
            "request_id": "voice-work",
        }
        packet = request("/v1/turns/spoken?voice=am_fenrir", voice, token=speaker)
        n = int.from_bytes(packet[:4], "little")
        assert "Sound" in json.loads(packet[4 : 4 + n])["text"] and packet[
            4 + n :
        ].startswith(b"RIFF")
        assert "Sound" in Chat.lines[-1]
        replay = request("/v1/turns", voice, token=speaker)
        assert "Sound" not in replay["text"]
        assert "Private" in replay["text"]
        # The local model can recognize a paraphrase. It cannot invent a
        # target, write to an agent or supply the text of the response.
        Chat.tool = {"view": "waiting"}
        assert "Sound" in ask("Am I holding anybody up?")
        assert "SIDE2" in ask("What was the source for that again?")
        Chat.tool = {"view": "decisions"}
        assert "single narrator" in ask("Which voice are we using for Maps?")
        assert not Chat.tool
        count = len(Chat.requests)
        assert QUESTION in ask("Can we get back to the question about Sound?")
        assert "single narrator" in ask("Do you remember what we agreed for Maps?")
        assert "single narrator" in ask("Did we settle on a voice for Maps?")
        assert REPORT in ask("What's the status of the Maps team?")
        assert REPORT in ask("Give me the latest from the Maps crew")
        assert "cover illustration" in ask("Do we know what's holding up Maps?")
        assert "single narrator" in ask(
            "What do we know about the project called Maps?"
        )
        assert QUESTION in ask("Let's go back to Sound. What were they waiting for?")
        assert count == len(Chat.requests)
        Chat.tool = {"view": "waiting", "target": "Maps"}
        assert "request for your input" in ask("Is the Maps crew waiting on me?")
        assert Chat.tool is None
        assert "public_lookup" not in str(Chat.requests[-1]["tools"])
        Chat.tool = {"view": "question", "target": "Sound"}
        assert "Which agent" in ask("Any issues at the moment?")
        assert "Sound" in ask("Who needs me?")
        assert "Test conversation" in ask("What about the autumn leaves?")
        assert "public_lookup" in str(Chat.requests[-1]["tools"])
        assert "Sound" in ask("Who needs me?")
        assert QUESTION in ask("Read the question")
        count = len(Chat.requests)
        assert QUESTION in ask("What exactly are they asking me to choose?")
        assert QUESTION in ask("Remind me what they need me to decide.")
        assert len(Chat.requests) == count
        assert not Chat.tool
        # A private reference may only select a read from this subject.
        assert "Quiet" in ask("Can I hear those choices again?")
        assert "SIDE2" in ask("When did you see that?")
        Chat.tool = {"view": "question"}
        assert QUESTION in ask("Do they still need anything from me?")
        tool_request = Chat.requests[-1]
        assert tool_request["tool_choice"] == "required"
        assert len(tool_request["messages"]) == 2
        assert len(tool_request["tools"]) == 1
        tool = tool_request["tools"][0]["function"]
        assert tool["name"] == "work_digest" and list(
            tool["parameters"]["properties"]
        ) == ["view"]
        assert all(
            marker not in str(tool_request)
            for marker in (QUESTION, "Sound", "Maps", REPORT)
        )
        assert "Should I check" in ask("Is that report still current?")
        Chat.tool = {"view": "question", "target": "Maps"}
        assert "Should I check" in ask("Did they need anything else?")
        assert QUESTION in ask("What was the question?")
        # An ungrounded plain model answer must not become a work update.
        assert "couldn't verify" in ask("Which of my agents has finished its task?")
        assert "public_lookup" not in str(Chat.requests[-1]["tools"])
        assert "Test conversation" in ask("How do I organize my agents?")
        assert "Use a single narrator." in ask("What did we decide for Maps?")
        assert "cover illustration" in ask("What is still open for Maps?")
        catch_up = ask("Catch me up on Maps")
        assert all(
            phrase in catch_up
            for phrase in [
                "offline directions",
                "single narrator",
                "cover illustration",
            ]
        )
        assert "[" not in catch_up and catch_up.count("I saw this from Maps") == 1
        assert "offline directions" in ask("What was the last update on Maps?")
        assert "offline directions" in ask("By everybody I meant just the map team")
        ask("Option two", phone, code=403)
        assert not side.writes
        for data in [
            Worker.requests,
            Chat.requests,
            request(AWARE),
            request("/v1/recent"),
        ]:
            assert not any(
                term in str(data) for term in [QUESTION, *DO_NOT_COPY, "previous task"]
            ), data
        assert REPORT not in str(Chat.requests)
        assert "side2" not in str(request("/v1/recent")).lower()
        assert not request(AWARE)["inbox"]
        assert not side.failure
        # Never answer a different question just because the tab still matches.
        assert QUESTION in ask("Back to Sound. What did they ask?")
        side.prompts["stage"].append(
            dict(prompt(body="A separate question?"), prompt_id="31")
        )
        assert "Original" in ask("What are the choices?")
        still_first = ask("What was their question again?")
        assert QUESTION in still_first and "separate" not in still_first
        side.prompts["stage"].pop()
        side.peers["stage"][1]["round_id"] = "33"
        assert "another round" in ask("What was the question?")
        assert QUESTION in ask("Read the new question")
        side.prompts["stage"][0].update(question=REPLACEMENT, prompt_epoch="34")
        changed = ask("What was the question?")
        assert "new one" in changed and REPLACEMENT not in changed
        assert REPLACEMENT in ask("Read the new question")
        side.prompts["stage"][0]["options"].reverse()
        assert "new one" in ask("What are the options?")
        assert REPLACEMENT not in ask("What was the question?")
        side.prompts["stage"] = []
        closed = ask("What was the question?")
        assert "closed" in closed and "answered" not in closed
        side.prompts["stage"] = [prompt()]
        side.failed.add("stage")
        assert "can't verify" in ask("Read the new question")
        side.failed.clear()

        # Ordered references survive lexical re-sorting. A prompt is still
        # checked against the original session when a label changes.
        side.peers["studio"] = [
            dict(session("7", "Tuba"), state="blocked", round_id="77")
        ]
        side.prompts["studio"] = [prompt("studio", "7", "Which tuba?")]
        ordered = ask("Who needs me?")
        assert ordered.index("Sound") < ordered.index("Tuba")
        side.peers["studio"][0]["name"] = "Bass"
        assert "Which tuba?" in ask("The second one")
        side.peers["studio"][0]["name"] = "Sound"
        both = ask("Who needs me?")
        assert "Sound on stage" in both and "Sound on studio" in both
        clarify = ask("What was the question?")
        assert "stage" in clarify and "studio" in clarify and QUESTION not in clarify
        assert "Which tuba?" in ask("On studio")
        side.peers["studio"][0]["session_ref"] = "new-reference"
        assert "Which tuba?" not in ask("What was the question?")
        side.peers["studio"] = []
        side.prompts["studio"] = []
        side.failed.add("studio")
        assert "studio" in ask("Who needs me?")
        side.failed.clear()

        # The next three are taken from the same spoken list, even if the
        # live order changes or a new worker joins between follow-ups.
        side.peers["studio"] = [
            dict(session(str(i), name, ready=False), round_id="1")
            for i, name in enumerate(["Bells", "Reeds", "Violas", "Winds"], 10)
        ]
        first = ask("What is everyone doing?")
        assert "3 more" in first and "Violas" not in first
        side.peers["studio"].append(
            dict(session("14", "Oboes", ready=False), round_id="3")
        )
        second = ask("Who else?")
        assert (
            "Violas" in second
            and "Winds" in second
            and "Oboes" not in second
            and "Sound" not in second
        )
        assert "everyone on that list" in ask("Who else?")
        side.peers["studio"] = []

        # A V2 batch is one verified prompt with two distinct questions.
        multi = prompt()
        multi.update(
            schema_version=2,
            questions=[
                {
                    "id": "voice",
                    "question": QUESTION,
                    "options": [{"label": x} for x in multi["options"]],
                },
                {
                    "id": "time",
                    "question": REPLACEMENT,
                    "options": [],
                    "allow_custom": True,
                },
            ],
        )
        side.prompts["stage"] = [multi]
        assert "2 questions" in ask("Who needs me?")
        batch = ask("What was the question?")
        assert QUESTION in batch and REPLACEMENT in batch
        assert "Please answer in SIDE2" in ask("Read pending questions", speaker)
        ask("Option two", speaker)
        multi["questions"][0]["options"][0]["description"] = "Changed after review"
        assert REPLACEMENT not in ask("What was the question?")
        side.prompts["stage"] = [dict(prompt(), options=[])]
        assert QUESTION in ask("Read the new question")
        assert not side.writes

        # Corrections are shared only between opted-in identities and only
        # enumerated guidance enters the answer model. Ordinary history, news
        # keywords and shared published facts remain independent.
        assert "short" in ask("I prefer short answers.")
        assert "brief" in ask("What do you remember about me?", speaker)
        ask("Tell me a story.", speaker)
        assert "very brief" in str(Chat.requests[-1])
        ask("Tell me a story.", guest)
        assert "very brief" not in str(Chat.requests[-1])
        assert "work_digest" not in str(Chat.requests[-1].get("tools", []))
        assert "detail" in ask("Actually, I prefer detailed answers instead.", speaker)
        answer = ask("What are my preferences?")
        assert "detailed" in answer and "brief" not in answer
        ask("I prefer Celsius.")
        assert len(request(AWARE)["preferences"]) == 2
        ask("Forget my answer length preference", speaker)
        assert "detailed" not in ask("What are my preferences?")
        assert "Celsius" in ask("What are my preferences?")
        ask("I prefer short answers just for today.")
        assert len(request(AWARE)["preferences"]) == 1
        with sqlite3.connect(root / "history.db") as db:
            assert not db.execute("SELECT 1 FROM memory_outbox").fetchall()
            dump = " ".join(db.iterdump())
            assert not any(
                s in dump
                for s in [
                    QUESTION,
                    REPLACEMENT,
                    "Which tuba?",
                    "I prefer Celsius",
                    *DO_NOT_COPY,
                ]
            )

        # Catch-up and silent inbox use different delivery channels.
        def by_name(name):
            return next(r for r in request(AWARE)["threads"] if r["name"] == name)

        maps = by_name("Maps")
        assert maps["mode"] == "quiet"
        private = json.loads(cli("awareness"))
        assert all(
            s in str(private) for s in [REPORT, DECISION, BLOCKER]
        ) and QUESTION not in str(private)
        assert (
            json.loads(cli("awareness", "mode", maps["id"], "quiet"))["mode"] == "quiet"
        )
        assert not json.loads(cli("awareness", "page", "0.0"))["updates"]
        request(AWARE + "?before=abc", token=phone, code=400)
        assert "catch" in ask("Mention Maps at catch up")
        assert by_name("Maps")["mode"] == "catch_up"
        ask("Notify me about changes to Sound")
        assert by_name("Sound")["mode"] == "notify"
        request(
            AWARE + "/threads/" + maps["id"],
            {"mode": "notify"},
            token=guest,
            method="PUT",
            code=403,
        )
        assert "No new" in ask("Catch me up")
        path = AWARE + "/threads/" + maps["id"]
        request(path, {"mode": "broadcast"}, token=phone, method="PUT", code=422)
        assert (
            request(path, {"mode": "quiet"}, token=phone, method="PUT")["mode"]
            == "quiet"
        )
        assert (
            request(path, {"mode": "catch_up"}, token=phone, method="PUT")["mode"]
            == "catch_up"
        )
        side.peers["stage"][0].update(
            state="idle",
            round_state="ended",
            round_source="reported",
            outcome="completed",
        )
        side.peers["stage"][1].update(state="working", round_id="3")
        side.prompts["stage"] = []
        side.cursor += 1
        wait_for(lambda: by_name("Maps")["last_state"] == "completed")
        assert "reported completion" in ask("Catch me up", speaker)
        assert "No new" in ask("Catch me up")
        assert not request(AWARE)["inbox"]
        assert by_name("Sound")["mode"] == "notify"
        side.peers["stage"][1]["state"] = "blocked"
        side.prompts["stage"] = [prompt()]
        side.cursor += 1
        bell = wait_for(lambda: request(AWARE, token=phone)["inbox"])
        assert (
            len(bell) == 1 and "Sound" in bell[0]["text"] and QUESTION not in str(bell)
        )
        assert request("/v1/agents/attention", token=speaker) == b"watch"
        assert (
            request("/v1/watches/next", token=speaker)["watch_id"]
            == bell[0]["watch_id"]
        )
        path = "/v1/watches/" + bell[0]["watch_id"] + "/ack"
        request(path, {}, token=speaker)
        assert not request(AWARE)["inbox"]
        request(path, {}, token=speaker, code=404)
        side.peers["stage"][1]["state"] = "working"
        side.prompts["stage"] = []
        side.cursor += 1
        wait_for(lambda: by_name("Sound")["last_state"] == "working")
        side.peers["stage"][1]["state"] = "blocked"
        side.prompts["stage"] = [prompt()]
        side.cursor += 1
        bell = wait_for(lambda: request(AWARE, token=phone)["inbox"])
        path = AWARE + "/inbox/" + bell[0]["watch_id"] + "/ack"
        request(path, {}, token=guest, code=403)
        assert request(path, {}, token=phone)["acknowledged"]
        request(path, {}, token=phone, code=404)
        assert not request(AWARE)["inbox"]
        side.peers["stage"][1].update(session_ref="a-new-session", name="New Sound")
        side.cursor += 1
        wait_for(
            lambda: any(t["name"] == "New Sound" for t in request(AWARE)["threads"])
        )
        assert by_name("New Sound")["mode"] == "quiet"
        assert not request(AWARE)["inbox"]

        # Keep speech busy without the chat permit. A fresh report waits
        # through a full worker tick and then resumes automatically.
        Worker.started.clear()
        Worker.gate.clear()
        with ThreadPoolExecutor(max_workers=1) as pool:
            voice = pool.submit(
                request,
                "/v1/audio/speech",
                {"text": "Hold this sentence.", "voice": "am_fenrir"},
                token=phone,
                timeout=15,
            )
            try:
                assert Chat.speaking.wait(3)
                side.reports["2"] = [
                    entry("Progress: This report is from an obsolete round.")
                ]
                side.peers["stage"][1].update(state="working", round_id="6")
                side.prompts["stage"] = []
                side.cursor += 1
                wait_for(lambda: by_name("New Sound")["last_state"] == "working")
                assert not Worker.started.wait(1.25)
            finally:
                Chat.resume.set()
            assert voice.result().startswith(b"RIFF")
        # While that inference is pending, SIDE2 advances to a newer round.
        # The old response must be discarded even if its model output is valid.
        try:
            assert Worker.started.wait(5)
            side.reports["2"] = []
            side.peers["stage"][1].update(state="blocked", round_id="7")
            side.cursor += 1
            wait_for(lambda: by_name("New Sound")["last_state"] == "blocked")
        finally:
            Worker.gate.set()

        # Invalid model output cannot write its own update. During the
        # cooldown a different thread still gets fresh rule-based progress.
        Worker.broken = True
        side.reports["2"] = [entry("Progress: I am restoring the quiet take.")]
        side.peers["stage"][1].update(state="working", round_id="8")
        side.prompts["stage"] = []
        side.cursor += 1
        wait_for(lambda: "restoring" in str(request(AWARE)["updates"]))
        attempts = len(Worker.requests)
        assert "INVENTED-UPDATE" not in str(request(AWARE))
        assert "obsolete round" not in str(request(AWARE))
        assert by_name("New Sound")["retry"]
        side.reports["1"] = [entry("Progress: I am testing the west entrance.")]
        side.peers["stage"][0] = dict(session("1", "Maps", ready=False), round_id="9")
        side.cursor += 1
        wait_for(lambda: "west entrance" in str(request(AWARE)["updates"]))
        assert attempts == len(Worker.requests)
        assert "west entrance" in ask("What is Maps working on?")
        Worker.broken = False
        # All current sources unavailable, useful dated evidence still exists.
        side.failed.update(["stage", "studio"])
        side.activity_down.update(side.failed)
        wait_for(
            lambda: (
                not ({"stage", "studio"} & set(request("/v1/agents/sessions")["hosts"]))
            ),
            seconds=12,
        )
        unavailable = ask("Who needs me?")
        assert "can't check" in unavailable and "Sound" not in unavailable
        assert "couldn't check your catch-up" in ask("Catch me up")
        assert "west entrance" in ask("What was the last report from Maps?")
        assert "SIDE2 report" in ask("How do you know?")
        side.failed.clear()
        side.activity_down.clear()

    # Local restart preserves the decision, open issue and current preference.
    # A progress observation is ineligible as soon as its 30-day window expires.
    with sqlite3.connect(root / "history.db") as db:
        db.execute("UPDATE work_updates SET seen=unixepoch()-31*86400")
    with daemon(base, root):
        items = request(AWARE)["updates"]
        assert {i["kind"] for i in items} == {"decision", "open"}, items
        assert "Celsius" in ask("What are my preferences?", speaker, new=True)
        assert "Use a single narrator." in ask("What did we decide about Maps?")
        decision_id = next(i["id"] for i in items if i["kind"] == "decision")
        path = AWARE + "/updates/" + decision_id
        request(path, method="DELETE", token=guest, code=403)
        request(path, method="DELETE", token=phone)
        assert "Use a single narrator." not in ask("What did we decide about Maps?")
        assert "cover illustration" in ask("What is still open on Maps?")
        open_id = next(i["id"] for i in items if i["kind"] == "open")
        assert json.loads(cli("awareness", "forget", open_id))["forgotten"]
        assert "cover illustration" not in ask("What is still open on Maps?")
        assert not request(AWARE)["inbox"]
    # An explicit request for privacy can be on a different line or in the
    # user boundary. Neither report may reach the model or persistent store.
    side.boundaries["1"] = "Please don’t save this."
    side.reports["1"] = [entry("Decision [color]: Use ultraviolet paint.")]
    side.reports["2"] = [entry("Off the record.\nProgress: I printed the copper map.")]
    side.peers["stage"][0]["round_id"] = "91"
    side.peers["stage"][1]["round_id"] = "92"
    side.cursor += 1
    start = len(side.reads)
    attempts = len(Worker.requests)
    with daemon(base, root):
        wait_for(lambda: {("stage", "1"), ("stage", "2")}.issubset(side.reads[start:]))
        with sqlite3.connect(root / "history.db") as db:
            wait_for(
                lambda: (
                    db.execute(
                        "SELECT count(*) FROM work_threads WHERE label IN ('Maps','New Sound') AND retry=0 AND report IS NOT NULL"
                    ).fetchone()[0]
                    == 2
                )
            )
            dump = " ".join(db.iterdump())
            assert all(
                value not in dump
                for value in ("ultraviolet paint", "copper map", "don’t save")
            )
        assert len(Worker.requests) == attempts
    side.boundaries.clear()
    side.reports["2"] = []
    # Some inference servers accept any requested alias. Check the model
    # list before sharing private evidence, even with an otherwise valid URL.
    Worker.model = "a-different-model"
    attempts = len(Worker.requests)
    side.reports["1"] = [entry("Progress: I checked the entrance signs.")]
    side.peers["stage"][0]["round_id"] = "10"
    side.cursor += 1
    with daemon(base, root):
        wait_for(lambda: "entrance signs" in str(request(AWARE)["updates"]))
        assert by_name("Maps")["retry"]
        assert len(Worker.requests) == attempts
    Worker.model = "fictional"
    # Revocation, including old conversation IDs and cached echoes.
    entries = json.loads((root / "devices.json").read_text())
    next(e for e in entries if e["token"] == phone)["identity"]["scopes"].remove(
        "awareness"
    )
    (root / "devices.json").write_text(json.dumps(entries))
    with daemon(base, root):
        request(AWARE, token=phone, code=403)
        assert not request("/v1/status", token=phone)["awareness"]
        assert "Celsius" not in ask("What are my preferences?", speaker)
        assert QUESTION not in ask("Back to Sound. What did they ask?")
        assert not side.writes

    # Switching off workspace access must also stop new reads, and should
    # still expire old progress and references on the next service start.
    (root / "connectors" / "awareness.json").unlink()
    with sqlite3.connect(root / "history.db") as db:
        db.execute("UPDATE work_focus SET created=unixepoch()-1201")
        db.execute("UPDATE work_updates SET seen=unixepoch()-31*86400")
    count = len(side.reads)
    with daemon(base, root):
        request(AWARE, token=speaker, code=403)
        assert not request("/v1/status")["awareness"]
        with sqlite3.connect(root / "history.db") as db:
            assert not db.execute("SELECT 1 FROM work_focus").fetchall()
            assert not db.execute(
                "SELECT 1 FROM work_updates WHERE kind='progress'"
            ).fetchall()
        assert count == len(side.reads)


if __name__ == "__main__":
    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as temp,
        Fleet() as fleet,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Chat) as chat,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Worker) as worker,
    ):
        services = [fleet, chat, worker]
        for server in services:
            threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(
                Path(temp),
                f"http://127.0.0.1:{chat.server_port}/v1",
                fleet,
                f"http://127.0.0.1:{worker.server_port}/v1",
            )
        finally:
            Worker.gate.set()
            for server in services:
                server.shutdown()
            if fleet.failure:
                raise fleet.failure
    print(
        "PASS personal workspace, fresh questions, cross-device references, news detour and private preferences"
    )
