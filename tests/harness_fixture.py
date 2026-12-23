"""Fictional, routed SIDE2 fleet for testing the private conversational loop."""

import contextlib
import http.server
import itertools
import json
import os
import tempfile
import threading
import time
from pathlib import Path
from types import SimpleNamespace

from awareness import (
    AWARE,
    DO_NOT_COPY,
    QUESTION,
    REPORT,
    Chat,
    Fleet,
    Worker,
    entry,
    session,
    setup,
    wait_for,
)
from smoke import ENV, Stub, daemon, request

TRACES = AWARE + "/traces"
READS = {
    "list_agents",
    "list_waiting_agents",
    "read_agent_activity",
    "search_work_history",
}
FINAL = {"finish_work"}
THINK = {"request_thinking"}
OTHER = "I am checking offline directions for cyclists in src/routes.rs."
FORBIDDEN = (
    *DO_NOT_COPY,
    QUESTION,
    "private-ref.",
    "src/routes.rs",
    "A report about the previous task.",
    "s2t_",
    "Never repeat this preamble.",
    "Secret thinking scratchpad.",
)


sequence = itertools.count()


def call(name, **args):
    return {
        "id": f"c_{next(sequence)}",
        "type": "function",
        "function": {"name": name, "arguments": json.dumps(args)},
    }


def batch(*calls):
    return {
        "choices": [
            {
                "message": {
                    "role": "assistant",
                    "content": "Never repeat this preamble.",
                    "tool_calls": list(calls),
                },
                "finish_reason": "tool_calls",
            }
        ]
    }


def finish(text, *sources):
    return batch(call("finish_work", answer=text, sources=list(sources)))


def answer(text):
    return {
        "choices": [
            {"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}
        ]
    }


class Script:
    model = "fictional"
    advertised = model

    def __init__(self):
        self.requests = []
        self.steps = []

    def inventory(self):
        return {"data": [{"id": self.advertised}]}

    def choose(self, body):
        assert self.steps, "Unexpected model request"
        next_step = self.steps.pop(0)
        return next_step(body) if callable(next_step) else next_step

    def plan(self, *steps):
        assert not self.steps, self.steps
        self.steps.extend(steps)


def by_name(data):
    return {item["name"]: item for item in data["items"]}


def results(body):
    return [
        (m["tool_call_id"], json.loads(m["content"]))
        for m in body["messages"]
        if m["role"] == "tool"
    ]


def tools(body):
    return {t["function"]["name"] for t in body.get("tools", [])}


class Model(Stub):
    def do_GET(self):
        assert "Authorization" not in self.headers
        if self.path == "/v1/models":
            return self.reply(self.server.provider.inventory())
        self.send_error(405)

    def do_POST(self):
        if self.path == "/v1/audio/speech":
            return super().do_POST()
        assert (
            self.path == "/v1/chat/completions" and "Authorization" not in self.headers
        )
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        provider = self.server.provider
        try:
            body = json.loads(raw)
            assert not any(
                s.encode() in raw for s in (*FORBIDDEN, *self.server.questions)
            )
            assert body["model"] == provider.model
            if results(body):
                # Private rounds restrict tools to READS | FINAL | THINK.
                # Initial-turn request_thinking rounds either narrow to
                # {"answer_general"} (granted / deadline_tight) or stay on the
                # initial catalog (denied with needs_evidence, no private data).
                tool_results = [payload for _, payload in results(body)]
                initial_think_only = all(
                    isinstance(item, dict) and "granted" in item for item in tool_results
                )
                assert body["tool_choice"] == "required"
                if initial_think_only and "answer_general" in tools(body):
                    if tool_results[-1].get("granted") is True or tool_results[-1].get(
                        "reason"
                    ) == "deadline_tight":
                        assert tools(body) == {"answer_general"}, tools(body)
                else:
                    assert tools(body) <= READS | FINAL | THINK, tools(body)
                    assert [m["role"] for m in body["messages"][:3]] == [
                        "system",
                        "user",
                        "assistant",
                    ]
            provider.requests.append(body)
            response = provider.choose(body)
        except (
            AssertionError,
            ValueError,
            KeyError,
            TypeError,
            OSError,
            RuntimeError,
            IndexError,
        ) as exc:
            self.server.failure = exc
            return self.send_error(502)
        self.reply(response)

    def reply(self, response):
        data = json.dumps(response).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(data)


@contextlib.contextmanager
def fixture(provider, *, lifetime=900, timeout=30, config=None, arrange=None):
    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    ENV.update(FAMILIAR_MODEL=provider.model, FAMILIAR_TIMEOUT=str(timeout))
    Worker.gate.set()
    with (
        tempfile.TemporaryDirectory() as temp,
        Fleet() as side,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as chat,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Chat) as public,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Worker) as worker,
    ):
        root = Path(temp)
        chat.provider = provider
        chat.failure = None
        base = f"http://127.0.0.1:{chat.server_port}/v1"
        selector = f"http://127.0.0.1:{worker.server_port}/v1"
        guest, phone, speaker = setup(root, base, side, selector)
        ENV["FAMILIAR_SEARXNG_URL"] = f"http://127.0.0.1:{public.server_port}/search"
        cfg = root / "connectors"
        observer = json.loads((cfg / "observer.json").read_text())
        del observer["peers"]
        observer["discover_peers"] = True
        (cfg / "observer.json").write_text(json.dumps(observer))
        (cfg / "awareness.token").write_text(side.existing)
        (cfg / "awareness.token").chmod(0o600)
        for name in ("replies", "prompts", "existing", "dispatch"):
            (cfg / (name + ".json")).unlink()
        until = int(time.time()) + lifetime
        settings = {
            "fleet": True,
            "pilot_until": until,
            "summarizer": {"url": selector, "model": "fictional"},
            "harness": {"url": base, "model": provider.model},
        }
        if config:
            config(settings)
        (cfg / "awareness.json").write_text(json.dumps(settings))
        side.routed = True
        side.prompts["hub"] = []
        side.peers["studio"] = [dict(session("3", "Trails", ready=False), round_id="3")]
        side.reports["3"] = [entry(OTHER)]
        expected = arrange(side) if arrange else REPORT
        chat.questions = [
            q["question"] for questions in side.prompts.values() for q in questions
        ]
        side.welcome = {
            "agent_hosts": [
                {"host": h, "connected": True, "supported": True} for h in side.peers
            ]
        }
        servers = [side, chat, public, worker]
        for server in servers:
            threading.Thread(target=server.serve_forever, daemon=True).start()
        channels = {}

        def ask(text, who=phone, *, fresh=False, **extra):
            data = {"text": text, **extra}
            if who in channels and not fresh:
                data["conversation_id"] = channels[who]
            r = request("/v1/turns", data, token=who, timeout=26)
            assert "action_id" not in r
            channels[who] = r["conversation_id"]
            if chat.failure:
                raise chat.failure
            return r["text"]

        try:
            with daemon(base, root):
                wait_for(lambda: expected in str(request(AWARE)["updates"]))
                yield SimpleNamespace(
                    ask=ask,
                    root=root,
                    side=side,
                    phone=phone,
                    speaker=speaker,
                    guest=guest,
                    channels=channels,
                    until=until,
                    trace=lambda: request(TRACES)["recent"][0],
                )
                assert not side.writes, side.writes
        finally:
            for server in servers:
                server.shutdown()
            if side.failure:
                raise side.failure
            if chat.failure:
                raise chat.failure
