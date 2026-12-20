"""Reviewed local excerpts, access isolation, confirmed writes and retry safety."""
import json
import secrets
import sys
import tempfile
from pathlib import Path

from smoke import ENV, cli, daemon, request

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import silverbullet_sync as sb


def run(root):
    space = root / "space"
    for folder in ["Projects", "Memory", "Skills"]:
        base = space / folder
        base.mkdir(parents=True)
        (base / "INDEX.md").write_text("# Index\n- [[Memory/pet]]\n")
    page = space / "Memory/pet.md"
    page.write_text("---\ntags: memory\n---\nThe puppy likes carrots.\n"
                    "The password should be kept safe.\n```\nSecret data\n```\n")
    (space / "Projects/excluded.md").symlink_to(page)
    assert list(sb.candidates(space)) == [("Memory/pet", "The puppy likes carrots.")]
    approved = {sb.fingerprint(p) for p in sb.candidates(space)}
    ENV["FAMILIAR_TOKEN_FILE"] = str(root / "client.token")
    cli("init")
    attached, other = (secrets.token_hex(32) for _ in range(2))
    devices = root / "devices.json"
    ENV["FAMILIAR_DEVICES_FILE"] = str(devices)
    devices.write_text(json.dumps([
        {"token": attached, "identity": {"id": "speaker", "scopes": ["chat", "memory", "agents"], "link_owner": True}},
        {"token": other, "identity": {"id": "other", "scopes": ["chat", "memory"]}},
    ]))

    def ask(text, **kw):
        return request("/v1/turns", {"text": text}, **kw)

    ENV["FAMILIAR_CONNECTORS"] = str(root)
    config = root / "library.json"
    config.write_text(json.dumps(sb.export(space, approved)))
    with daemon("http://127.0.0.1:1/v1", root):
        ask("Search my memory for puppy", token=other, code=403)
        assert "carrots" in ask("What do you remember about puppy?")["text"]
        assert "carrots" in ask("Search my memory for puppy", token=attached)["text"]
        assert not ask("Remember that my password is bunny").get("action_id")
        fact = ask("Remember that my favorite drink is tea.", token=attached)
        assert "tea" in fact["action_preview"]
        assert "tea" not in ask("Search my memory for drink")["text"]
        path = "/v1/actions/" + fact["action_id"] + "/confirm"
        request(path, {}, code=404)
        assert request(path, {}, token=attached)["state"] == "saved"
        request(path, {}, token=attached, code=404)
        assert "tea" in ask("Search my memory for drink")["text"]

    sb.prepare_voice(space)
    config.write_text(json.dumps(sb.export(space, approved, str(space))))
    with daemon("http://127.0.0.1:1/v1", root):
        assert "carrots" in ask("Search my memory for puppy")["text"]
        page.write_text("The puppy prefers spinach.")
        assert not sb.export(space, approved)["excerpts"]
        assert "carrots" not in ask("Search my memory for puppy")["text"]
        assert "tea" in ask("Search my memory for drink")["text"]
        assert "tea" not in str(request("/v1/conversations"))
        second = ask("Remember that I like riding trains.")
        path = "/v1/actions/" + second["action_id"] + "/confirm"
        assert request(path, {})["text"] == "Saved to SilverBullet."
    with daemon("http://127.0.0.1:1/v1", root):
        assert "tea" in ask("Search my memory for drink")["text"]
        page = (space / "Memory/familiar-voice.md").read_text()
        assert page.count("tea.") == 1 and page.count("trains.") == 1


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        run(Path(tmp))
    print("PASS screened excerpts, opt-in scopes, reviewed personal facts and atomic retry")
