"""Optional contract test using a disposable SIDE2 daemon and an inert terminal.

python3 tests/awareness_side2.py FAMILIAR SIDE2D_SOURCE SIDE2D_BINARY PTY_FIXTURE
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

from smoke import ENV, cli, configure_tls, daemon, request


def check(root, exe, fixture):
    from agent_ws_test import cleanup_session, connect, ok, seed, wait
    from mcp_failover_test import RawMcpBridge
    from phase3_auth_mesh_test import free_tcp_port
    from ws_v2_test import start_daemon, stop_daemon

    # All sockets and credentials here belong to the temporary workspace.
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(("SIDE2_", "FAMILIAR_", "CODEX_"))
    }
    env.update(HOME=str(root / "home"), SIDE2_FLEET_FILE="/dev/null")
    base = "http://127.0.0.1:1/v1"
    cfg = root / "connectors"
    cfg.mkdir()
    ENV.update(
        FAMILIAR_CONNECTORS=str(cfg), FAMILIAR_TOKEN_FILE=str(root / "owner.token")
    )
    cli("init")
    configure_tls(root, base)
    (root / "key.pem").chmod(0o600)
    port = free_tcp_port()
    space, tab, private = seed(exe, root, fixture)
    with ExitStack() as stack:
        proc, ipc, path = start_daemon(
            exe,
            root,
            extra_args=[
                "--ws-v2-tls-listen",
                f"127.0.0.1:{port}",
                "--ws-v2-tls-cert",
                str(root / "cert.pem"),
                "--ws-v2-tls-key",
                str(root / "key.pem"),
            ],
        )
        stack.callback(stop_daemon, proc)
        admin, hello = connect(stack, path)
        host = hello["peer_id"]
        url = f"wss://127.0.0.1:{port}/v2"

        def issue(name, scopes):
            cred = ok(
                admin, "token.issue", label="test-" + name, scopes=scopes, hosts=[host]
            )
            token = cfg / (name + ".token")
            token.write_text(cred["token"])
            token.chmod(0o600)
            shutil.copy(root / "cert.pem", cfg / (name + "-ca.pem"))

        issue("observer", "agent:observe")
        (cfg / "observer.json").write_text(
            json.dumps({"url": url, "host": host, "use_agent_api": True})
        )
        for kind, scope, config in [
            ("prompt", "prompt:read", "prompts.json"),
            ("reply", "transcript:read", "replies.json"),
        ]:
            issue(kind + "-" + host, "agent:observe," + scope)
            (cfg / config).write_text(json.dumps({host: {"url": url, "peer_id": host}}))
        (cfg / "awareness.json").write_text(json.dumps({"hosts": [host]}))

        snap = ok(admin, "agent.snapshot")
        sid = ok(
            admin,
            "agent.launch",
            epoch=snap["epoch"],
            profile_id="review",
            space_id=space,
            tab_id=tab,
            request_id="fixture",
        )["session_id"]
        stack.callback(cleanup_session, ipc, sid, private)
        wait(lambda: (private / "received").exists())
        wait(lambda: ok(admin, "agent.snapshot")["sessions"][0]["can_message"])

        # A fabricated local rollout with a user boundary and a report. SIDE2
        # resolves it from this session, just as for the ordinary reply API.
        external = "01a29600-0000-7000-8000-00000000000b"
        folder = root / "home" / ".codex" / "sessions" / "2026" / "12" / "20"
        folder.mkdir(parents=True, exist_ok=True)
        report = "I am testing offline directions near the entrance."
        rows = [
            {"type": "session_meta", "payload": {"id": external, "cwd": str(private)}}
        ]
        for role, text in [
            ("user", "PLAIN-USER-FIXTURE"),
            ("assistant", report + "\nDecision [voice]: Keep one reader."),
        ]:
            rows.append(
                {
                    "type": "response_item",
                    "payload": {
                        "type": "message",
                        "id": role,
                        "role": role,
                        "content": [
                            {
                                "type": "input_text"
                                if role == "user"
                                else "output_text",
                                "text": text,
                            }
                        ],
                    },
                }
            )
        (folder / f"rollout-2026-12-20T19-28-50-{external}.jsonl").write_text(
            "".join(
                json.dumps({"timestamp": f"2026-12-20T19:28:5{i}Z", **item}) + "\n"
                for i, item in enumerate(rows)
            )
        )
        subprocess.run(
            [
                exe,
                "ctl",
                "--socket",
                ipc,
                "register-session",
                sid,
                "--harness",
                "codex",
                "--external-id",
                external,
                "--cwd",
                str(private),
            ],
            env=env,
            timeout=5,
            check=True,
        )
        with daemon(base, root):
            wait(lambda: len(request("/v1/awareness")["updates"]) == 2, timeout=10)
            digest = json.loads(cli("awareness"))
            assert report in str(digest) and "PLAIN-USER-FIXTURE" not in str(digest)
            assert (
                "Keep one reader"
                in json.loads(cli("ask", "What did we decide for Review?"))["text"]
            )
            # Only the local test client owns this prompt. Familiar receives
            # read scopes only and has no way to submit an answer here.
            ctl = root / "side2ctl"
            ctl.symlink_to(exe)
            asker = RawMcpBridge(ctl, ipc, env=env)
            stack.callback(asker.close)
            asker.initialize()
            question = "Which of the two entrances should appear first?"
            asker.send(
                "tools/call",
                {
                    "name": "side2_ask_user",
                    "arguments": {
                        "session_id": int(sid),
                        "question": question,
                        "options": ["North", "South"],
                    },
                },
            )
            wait(lambda: ok(admin, "prompt.list")["prompts"])
            lead = json.loads(cli("ask", "Who needs me?"))
            assert "Review" in lead["text"] and "one question" in lead["text"], lead[
                "text"
            ]
            follow = json.loads(
                cli("ask", "What was the question?", "-c", lead["conversation_id"])
            )
            assert question in follow["text"], follow["text"]
            assert len(ok(admin, "prompt.list")["prompts"]) == 1
            assert question not in str(request("/v1/awareness"))
            assert not (private / "received").read_bytes()
            print(
                "PASS isolated SIDE2 TLS, real transcript resolution, read-only prompt list and CLI follow-up"
            )


if __name__ == "__main__":
    _, _, source, binary, fixture_path = sys.argv
    sys.path.insert(0, str(Path(source).resolve() / "tests"))
    with tempfile.TemporaryDirectory() as temporary:
        check(
            Path(temporary),
            str(Path(binary).resolve()),
            str(Path(fixture_path).resolve()),
        )
