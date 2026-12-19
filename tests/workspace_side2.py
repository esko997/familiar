"""Optional local end-to-end test. Two isolated Side2 daemons, no real agents.

python3 tests/workspace_side2.py FAMILIAR SIDE2D_SOURCE SIDE2D_BINARY PTY_FIXTURE
"""

import json
import os
import shutil
import sys
import tempfile
from contextlib import ExitStack, closing
from pathlib import Path

from smoke import ENV, cli, configure_tls, daemon, request


def check(root, side2, fixture):
    from agent_ws_test import ok, seed, wait
    from phase3_auth_mesh_test import free_tcp_port
    from ws_v2_test import UnixWsClient, register_peer, start_daemon, stop_daemon

    base = "http://127.0.0.1:1/v1"
    cfg = root / "connectors"
    cfg.mkdir()
    ENV["FAMILIAR_CONNECTORS"] = str(cfg)
    ENV["FAMILIAR_TOKEN_FILE"] = str(root / "owner.token")
    cli("init")
    configure_tls(root, base)
    os.chmod(root / "key.pem", 0o600)
    tls = free_tcp_port()
    space, tab, private = seed(side2, root, fixture)
    work = root / "temporary"
    work.mkdir()
    tools = {}
    for name in ["codex", "claude", "agy"]:
        script = work / name
        # Record the actual argv and hold an inert terminal open.
        script.write_text(
            "#!/usr/bin/python3\nimport json,sys,time,pathlib\npathlib.Path(pathlib.Path(sys.argv[0]).name+'.args').write_text(json.dumps(sys.argv[1:]))\ntime.sleep(35)\n"
        )
        script.chmod(0o700)
        tools[name] = str(script)
    with ExitStack() as stack:
        peer, ipc_peer, _ = start_daemon(side2, root / "peer")
        stack.callback(stop_daemon, peer)
        proc, ipc, path = start_daemon(
            side2,
            root,
            extra_args=[
                "--ws-v2-tls-listen",
                f"127.0.0.1:{tls}",
                "--ws-v2-tls-cert",
                str(root / "cert.pem"),
                "--ws-v2-tls-key",
                str(root / "key.pem"),
            ],
        )
        stack.callback(stop_daemon, proc)
        register_peer(side2, ipc, ipc_peer)

        def ready():
            with closing(UnixWsClient(path)) as c:
                return any(
                    p["host"] == "peer2" and p["connected"] and p["supported"]
                    for p in c.recv_json()["agent_hosts"]
                )

        wait(ready)
        admin = stack.enter_context(closing(UnixWsClient(path)))
        hub = admin.recv_json()["peer_id"]

        def issue(name, scopes):
            entry = ok(
                admin,
                "token.issue",
                label="test-" + name,
                scopes=scopes,
                hosts=[hub, "peer2"],
            )
            secret = cfg / (name + ".token")
            secret.write_text(entry["token"])
            secret.chmod(0o600)

        issue("dispatch", "agent:observe,agent:launch,agent:message:owned")
        issue("workspace", "agent:observe,workspace:write,term:lifecycle,fleet:route")
        shutil.copy(root / "cert.pem", cfg / "dispatch-ca.pem")
        (cfg / "dispatch.json").write_text(
            json.dumps(
                {
                    "host": hub,
                    "url": f"wss://127.0.0.1:{tls}/v2",
                    "peers": {"desk": hub},
                    "defaults": {
                        hub: {
                            "space": "Example",
                            "tab": "Tasks",
                            "profile": "review",
                            "restrict": {"space_id": space, "tab_id": tab},
                        }
                    },
                }
            )
        )
        (cfg / "workspace.json").write_text(
            json.dumps(
                {
                    "hosts": {
                        h: {"cwd": str(work), "executables": tools}
                        for h in (hub, "peer2")
                    }
                }
            )
        )

        def ask(text):
            return request("/v1/turns", {"text": text})

        def launch(text, expected, parts):
            turn = ask(text)
            assert "action_id" in turn, turn["text"]
            assert all(p in turn["action_preview"] for p in parts), turn[
                "action_preview"
            ]
            url = "/v1/actions/" + turn["action_id"]
            outcome = request(url + "/confirm", {})
            assert outcome["state"] == expected, outcome
            request(url + "/confirm", {}, code=404)
            assert request(url + "/receipt") == outcome
            return url, outcome

        with daemon(base, root):
            assert request("/v1/status")["workspace"]
            new = "Create a new space called Hardware Experiments on Peer Two, with a tab called Matrix and a Codex agent named Matrix Dev. Have it investigate lights."
            url, receipt = launch(
                new,
                "launched",
                ["peer2", "Hardware Experiments", "Matrix Dev", "investigate lights."],
            )
            wait(lambda: (work / "codex.args").exists())
            assert json.loads((work / "codex.args").read_text()) == [
                "--",
                "investigate lights.",
            ]
            assert "action_id" not in ask(new)
            launch(
                "Create a new tab called Color in Hardware Experiments on peer2 with a Claude agent named Palette to Check colors.",
                "launched",
                ["Palette", "claude", "Color"],
            )
            wait(lambda: (work / "claude.args").exists())
            assert json.loads((work / "claude.args").read_text()) == [
                "--",
                "Check colors.",
            ]
            launch(
                "Launch in a GY agent named Scope under Hardware Experiments Matrix on Peer Two to Check wiring.",
                "launched",
                ["agy", "Scope", "tab settings"],
            )
            wait(lambda: (work / "agy.args").exists())
            assert json.loads((work / "agy.args").read_text()) == [
                "--prompt-interactive",
                "Check wiring.",
            ]
            launch(
                "Create a space called Seed on desk", "created", ["Create space Seed"]
            )
            launch(
                "Create a tab called Bare in Seed on desk",
                "created",
                ["Use space Seed", "Create tab Bare"],
            )
            launch(
                "Create a tab called Sensors in Example on desk with a Codex agent named Scout to check sensors.",
                "submitted",
                ["Review", "Scout", "Sensors"],
            )
            wait(lambda: b"check sensors." in (private / "received").read_bytes())
            changed = ask("Create a tab called Stale in Example on desk")
            ok(admin, "tab.create", title="Stale", space_id=space)
            assert (
                request("/v1/actions/" + changed["action_id"] + "/confirm", {})["state"]
                == "failed"
            )
            assert (
                sum(t["title"] == "Stale" for t in ok(admin, "agent.snapshot")["tabs"])
                == 1
            )
        with daemon(base, root):
            assert request(url + "/receipt") == receipt
            request(url + "/confirm", {}, code=404)
        assert b"investigate lights" not in (root / "history.db").read_bytes()
        (private / "stop").touch()
        print(
            "PASS local and fleet workspace creation, three inert harnesses, profile launch, rename, task, collision and durable receipts"
        )


if __name__ == "__main__":
    sys.path.insert(0, str(Path(sys.argv[2]).resolve() / "tests"))
    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), str(Path(sys.argv[3]).resolve()), Path(sys.argv[4]).resolve())
