"""End-to-end conversational routing with synthetic model, notes and Side2."""

import http.server
import json
import os
import secrets
import shutil
import tempfile
import threading
from pathlib import Path
from typing import ClassVar

from smoke import ENV, Stub, daemon, request

from dispatch import PEER, Side2, configure, route


class Model(Stub):
    requests: ClassVar[list] = []
    result: ClassVar[dict] = {}

    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        assert "Authorization" not in self.headers
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.requests.append(req)
        choice = self.result.pop(0) if isinstance(self.result, list) else self.result
        body = json.dumps({"choices": [choice]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def setup(root, base, side):
    guest = configure(root, side, base)
    cfg = root / "connectors"
    (cfg / "workspace.json").write_text(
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
    (cfg / "workspace.token").write_text(side.workspace)
    (cfg / "workspace.token").chmod(0o600)
    (cfg / "notes.origin").write_text("https://127.0.0.1:1")
    (cfg / "notes.token").write_text("sy1_" + secrets.token_urlsafe(32))
    shutil.copy(ENV["FAMILIAR_TLS_CERT"], cfg / "notes-ca.pem")
    ENV.update(
        FAMILIAR_MODEL="muse-glimmer-1.5-30b",
        FAMILIAR_CONVERSATIONAL="true",
        FAMILIAR_SEARXNG_URL=base.removesuffix("/v1") + "/search",
        FAMILIAR_IMAGE_URL=base.removesuffix("/v1") + "/sdapi/v1/txt2img",
    )
    return guest


def choose(method, **kwargs):
    call = {
        "type": "function",
        "id": "fixture",
        "function": {"name": method, "arguments": json.dumps(kwargs)},
    }
    Model.result = {
        "message": {"content": "I already did it!", "tool_calls": [call]},
        "finish_reason": "tool_calls",
    }


def check(root, base, side):
    guest = setup(root, base, side)
    publisher = secrets.token_hex(32)
    registry = root / "devices.json"
    devices = json.loads(registry.read_text())
    devices.append(
        {"token": publisher, "identity": {"id": "feed", "scopes": ["publish"]}}
    )
    registry.write_text(json.dumps(devices))
    turns = "/v1/turns"
    with daemon(base, root):
        assert request("/v1/status")["conversational"]
        choose(
            "draft_launch",
            host="lab",
            tab="tools lab",
            agent_type="claude",
            task="investigate the blinking lights",
        )
        data = {
            "text": "In tools lab over on lab could we get Claude to investigate the blinking lights?",
            "request_id": "propose",
        }
        proposed = request(turns, data)
        assert "Launch claude" in proposed["action_preview"], proposed
        assert "investigate the blinking lights" in proposed["action_preview"]
        assert "I already" not in str(proposed)
        assert request(turns, data) == proposed and len(Model.requests) == 1
        assert not side.writes and not side.steps
        assert Model.requests[0]["tool_choice"] == "auto"
        assert Model.requests[0]["chat_template_kwargs"] == {"reasoning_effort": "low"}
        request(route(proposed, "cancel"), {})
        request(route(proposed), {}, code=404)
        choose("agent_status", target="Garden Fox")
        status = request(
            turns,
            {
                "text": "Has Garden Fox wrapped up yet?",
                "conversation_id": proposed["conversation_id"],
            },
        )
        assert "Side2" in status["text"] and "already" not in str(status)
        assert "blinking" not in str(Model.requests[-1])
        choose("agent_status", target="Garden Fox")
        request(
            turns,
            {"text": "Is it stuck?", "conversation_id": status["conversation_id"]},
        )
        assert "Has Garden Fox" in str(Model.requests[-1]["messages"])
        assert status["text"] not in str(Model.requests[-1])
        request(
            "/v1/agents",
            {
                "hosts": ["workbench"],
                "offline": 0,
                "agents": [
                    {
                        "host": "workbench",
                        "project": "Canopy",
                        "task": "Garden Fox",
                        "state": "working",
                        "needs_input": False,
                    }
                ],
            },
            method="PUT",
            token=publisher,
            code=204,
        )
        calls = len(Model.requests)
        direct = request(turns, {"text": "Which agents are working?"})
        assert "Garden Fox" in direct["text"] and len(Model.requests) == calls
        exact = request(turns, {"text": "Is the Garden Fox agent still busy?"})
        assert "working" in exact["text"] and len(Model.requests) == calls
        choose("agent_status", target="Garden Fox", filter="summary")
        fresh = request(turns, {"text": "Has the Garden Fox agent wrapped up yet?"})
        assert "working" in fresh["text"] and len(Model.requests) == calls + 1
        assert "Canopy" not in str(Model.requests) and publisher not in str(
            Model.requests
        )
        choose("public_lookup")
        private = request(turns, {"text": "Start an agent on lab to check the boiler"})
        assert "public_lookup" not in str(Model.requests[-1]["tools"])
        assert "action_id" not in private and not Stub.queries
        choose("draft_workspace", host="lab", new_space="New Garden", new_tab="Lights")
        draft = request(
            turns,
            {
                "text": "Could we make a home for Lights in a new space New Garden on lab?"
            },
        )
        assert "Create tab Lights" in draft["action_preview"]
        assert "Launch" not in draft["action_preview"]
        choose("draft_note", title="LEDs", content="save the amber lens", append=False)
        note = request(turns, {"text": "Jot this down for LEDs, save the amber lens"})
        assert "amber lens" in note["action_preview"]
        choose("draft_image", subject="a friendly owl")
        image = request(turns, {"text": "I'd love to see a picture of a friendly owl"})
        assert "a friendly owl" in image["action_preview"] and not Stub.draws
        request(route(image, "cancel"), {})
        choose(
            "draft_message",
            host="hub",
            name="garden-dev",
            text="check the lights",
            existing=True,
        )
        msg = request(
            turns, {"text": "Could you have the existing garden-dev check the lights?"}
        )
        assert "check the lights" in msg["action_preview"], msg
        # A guest gets no tools. A provider can't add its own credentials,
        # call a confirmation or smuggle a second tool call after a valid one.
        forbidden = request(turns, {"text": "Give Garden Fox a job"}, token=guest)
        assert "action_id" not in forbidden and "tools" not in Model.requests[-1]
        for invalid in [
            "confirm",
            "close_shell",
            "truncated",
            "double",
            "extra",
            "type",
        ]:
            choose("draft_launch", agent_type="claude", host="lab")
            calls = Model.result["message"]["tool_calls"]
            if invalid == "truncated":
                Model.result["finish_reason"] = "length"
            elif invalid == "double":
                calls.append(calls[0])
            elif invalid == "extra":
                choose("draft_launch", host="lab", argv=["surprise"])
            elif invalid == "type":
                choose("draft_launch", host=5)
            else:
                choose(invalid)
            declined = request(turns, {"text": "Could someone check the garden?"})
            assert "action_id" not in declined and "haven't taken" in declined["text"]
        Model.result = {
            "message": {"content": "Which agent did you mean?"},
            "finish_reason": "stop",
        }
        answer = request(turns, {"text": "Don't start an agent. What did you mean?"})
        assert answer["text"] == "Which agent did you mean?"
        assert not side.writes and not side.steps
        assert all(
            key not in str(Model.requests)
            for key in [
                side.workspace,
                side.existing,
                side.token,
                "private-ref.",
                "HIDDEN-PROMPT",
            ]
        )


def main():
    os.environ["no_proxy"] = ENV["NO_PROXY"] = ENV["no_proxy"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Side2() as side,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as model,
    ):
        for server in (side, model):
            threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(Path(tmp), f"http://127.0.0.1:{model.server_port}/v1", side)
        finally:
            side.shutdown()
            model.shutdown()
            if side.failure:
                raise side.failure
    print(
        "PASS conversational tools, approvals, replay, private context, scopes and malformed calls"
    )


if __name__ == "__main__":
    main()
