"""Side2 prompt races, session binding and explicit one-use confirmation."""
import http.server
import json
import os
import shutil
import tempfile
import threading
from pathlib import Path

from smoke import ENV, Stub, daemon, request
from dispatch import Side2, configure


class Prompts(Side2):
    def __init__(self):
        super().__init__()
        self.prompt = dict(daemon_id="8", session_id="9", prompt_epoch="12", prompt_id="4",
                           question="Use the secret garden?", options=["No", "Only for testing"])
        self.prompts = [self.prompt]

    def observe(self, conn):
        while True:
            try:
                cmd = conn.receive_frame()
            except (ValueError, ConnectionError, TimeoutError):
                return
            rid = cmd.pop("id")
            if cmd["type"] == "prompt.list":
                data = {"prompts": self.prompts}
            elif cmd["type"] == "agent.snapshot":
                data = self.handle_rpc(cmd)
            else:
                assert cmd["type"] == "prompt.answer"
                self.writes.append(cmd)
                assert cmd["option_index"] == 1
                data = dict(prompt_id="4", prompt_epoch="12", option_index=1, status="answered")
                self.prompts = []
            conn.send_frame({"type": "response", "id": rid, "ok": True, "payload": data})


def check(root, base, side, guest):
    cfg = root / "connectors"
    for suffix in [".token", "-ca.pem"]:
        shutil.copy(cfg / ("existing" + suffix), cfg / ("prompt-lab" + suffix))
    (cfg / "prompts.json").write_text(json.dumps(
        {"lab": {"url": f"wss://127.0.0.1:{side.server_port}/v2", "peer_id": "hub"}}))
    with daemon(base, root):
        def ask(text, **kw):
            return request("/v1/turns", {"text": text, "conversation_id": thread}, **kw)

        thread = None
        ask("Pending questions", token=guest, code=403)
        first = ask("What needs my input?")
        assert "secret garden" in first["text"] and "Only for testing" in first["text"], first
        assert not ask("option 2").get("action_id")
        thread = first["conversation_id"]
        assert not ask("option 7").get("action_id")

        def choose():
            prop = ask("Answer option two.")
            assert "Send option 2\nOnly for testing" in prop["action_preview"]
            return "/v1/actions/" + prop["action_id"] + "/confirm"

        endpoint = choose()
        side.prompt["options"][0] = "Actually yes"
        assert request(endpoint, {})["state"] == "failed"
        side.prompt["options"][0] = "No"
        endpoint = choose()
        side.local[0]["session_ref"] = "replaced"
        assert request(endpoint, {})["state"] == "failed"
        side.local[0]["session_ref"] = "private-ref.9"
        endpoint = choose()
        assert not side.writes
        result = request(endpoint, {})
        assert result["state"] == "answered", result
        request(endpoint, {}, code=404)
        assert len(side.writes) == 1 and side.writes[0]["request_id"] == endpoint.split("/")[-2]
        assert "no open" in ask("Read pending questions")["text"]
        assert not Stub.calls and "secret garden" not in str(request("/v1/conversations/" + thread))


if __name__ == "__main__":
    os.environ["no_proxy"] = ENV["NO_PROXY"] = ENV["no_proxy"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Prompts() as side,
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
        "PASS structured question review, stale selection rejection and one-shot confirmation"
    )
