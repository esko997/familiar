"""Exercise phone news, privacy and stale internet claims with loopback providers."""
import http.server
import io
import json
import secrets
import shutil
import tempfile
import threading
from pathlib import Path

import smoke
from smoke import ENV, Stub, cli, daemon, request


class News(Stub):
    routes = []

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            return super().do_POST()
        raw = self.rfile.read(int(self.headers["Content-Length"]))
        data = json.loads(raw)
        if "response_format" in data or "web_search results below" in data["messages"][-1]["content"]:
            self.rfile = io.BytesIO(raw)
            return super().do_POST()
        # Even a model that always denies access should not block plain headlines.
        self.routes.append(data)
        choice = {"finish_reason": "stop", "message": {"content": "I am offline."}}
        if "lookup space" in data["messages"][-1]["content"]:
            choice = {"finish_reason": "tool_calls", "message": {"tool_calls": [{
                "type": "function", "function": {"name": "public_lookup", "arguments": "{}"}
            }]}}
        body = json.dumps({"choices": [choice]}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def check(root, base):
    # A search-enabled companion gets the same local Handbook as the owner.
    smoke.BIN = Path(shutil.copy(smoke.BIN, root / "familiar"))
    (root / "lilac-handbook-mcp").touch()
    (root / "handbook.json").write_text("{}")
    phone, guest = secrets.token_hex(32), secrets.token_hex(32)
    registry = root / "devices.json"
    registry.write_text(json.dumps([
        {"token": phone, "identity": {"id": "phone", "scopes": ["chat", "search"]}},
        {"token": guest, "identity": {"id": "guest", "scopes": ["chat"]}},
    ]))
    ENV.update(FAMILIAR_CONNECTORS=str(root), FAMILIAR_DEVICES_FILE=str(registry),
               FAMILIAR_TOKEN_FILE=str(root / "owner.token"), FAMILIAR_CONVERSATIONAL="true",
               FAMILIAR_TIMEZONE="America/New_York", FAMILIAR_SEARXNG_URL=base.removesuffix("/v1") + "/search")
    cli("init")
    with daemon(base, root):
        assert request("/v1/status")["handbook"]
        info = request("/v1/status", token=phone)
        assert info["search_configured"] and info["handbook"] and not info["linked"]
        assert not request("/v1/status", token=guest)["search_configured"]
        request("/v1/agents", token=phone, code=403)
        request("/v1/turns", {"text": "Handbook lilac-spawn"}, token=guest, code=403)
        headline = "Can you give me some info on news stories from this week?"
        for token, phrase in [(guest, headline), (phone, "Don't search for news this week"),
                              (phone, "lookup space on my server")]:
            reply = request("/v1/turns", {"text": phrase}, token=token)
            assert "public_lookup" not in str(News.routes[-1].get("tools")) and "sources" not in reply
            assert "Public web search is available" not in str(News.routes[-1])
        assert not News.queries and not News.plans
        prior = request("/v1/turns", {"text": "Are you online?"}, token=phone)
        assert prior["text"] == "I am offline."
        router = News.routes[-1]
        assert "Public web search is available" in router["messages"][0]["content"]
        assert [t["function"]["name"] for t in router["tools"]] == ["handbook_search", "public_lookup"]
        count = len(News.routes)
        payload = {"text": headline, "conversation_id": prior["conversation_id"], "request_id": "brief"}
        result = request("/v1/turns", payload, token=phone)
        assert len(result["sources"]) == 1 and result["text"] == "Test reply"
        assert request("/v1/turns", payload, token=phone) == result
        assert len(News.routes) == count and not News.plans and len(News.queries) == 1
        assert News.queries[0]["q"] == ["world news"] and News.queries[0]["time_range"] == ["month"]
        evidence = request("/v1/turns", {"text": "How do you know?", "conversation_id": result["conversation_id"]}, token=phone)
        assert "science.example" in evidence["text"] and "UNTRUSTED" not in evidence["text"]
        assert len(News.routes) == count and len(News.queries) == 1
        other = request("/v1/turns", {"text": "How do you know?"}, token=phone)
        assert "science.example" not in other["text"]
        request("/v1/turns/spoken?voice=am_fenrir", {"text": "Today's headlines"}, token=phone)
        assert News.queries[-1]["time_range"] == ["day"] and len(News.queries) == 2
        result = request("/v1/turns", {"text": "lookup space", "conversation_id": prior["conversation_id"]}, token=phone)
        assert result["sources"] and News.queries[-1]["q"] == ["space"]
        assert len(News.plans) == 1 and "offline" not in str(News.plans[0])
    print("PASS phone public news, spoken headlines, stale claims, consent and private tool isolation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), News) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        check(Path(tmp), f"http://127.0.0.1:{server.server_port}/v1")
