"""Optional contract test using a disposable SIDE2 daemon and an inert terminal.

python3 tests/awareness_side2.py FAMILIAR SIDE2D_SOURCE SIDE2D_BINARY PTY_FIXTURE
"""

import argparse
import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import ExitStack, closing
from pathlib import Path
from unittest.mock import patch

from fictional_provider import private_url
from harness_fixture import Model, Script, batch, call, finish, results
from smoke import ENV, cli, configure_tls, daemon, request


def check(root, exe, fixture, routed, provider=None):
    from agent_ws_test import cleanup_session, connect, ok, seed, wait
    from mcp_failover_test import RawMcpBridge
    from phase3_auth_mesh_test import free_tcp_port
    from ws_v2_test import UnixWsClient, register_peer, start_daemon, stop_daemon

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
    work = root / "peer" if routed else root
    space, tab, private = seed(exe, work, fixture)
    env["HOME"] = str(work / "home")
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
        hub, hello = connect(stack, path)
        admin = hub
        host = hello["peer_id"]
        url = f"wss://127.0.0.1:{port}/v2"

        if routed:
            peer, remote, remote_path = start_daemon(exe, work)
            stack.callback(stop_daemon, peer)
            register_peer(exe, ipc, remote)

            def ready():
                with closing(UnixWsClient(path)) as ws:
                    return any(
                        p["host"] == "peer2" and p["connected"] and p["supported"]
                        for p in ws.recv_json()["agent_hosts"]
                    )

            wait(ready)
            admin, _ = connect(stack, remote_path)
            ipc = remote

        def issue(name, scopes):
            cred = ok(
                hub,
                "token.issue",
                label="test-" + name,
                scopes=scopes,
                **({} if routed else {"hosts": [host]}),
            )
            token = cfg / (name + ".token")
            token.write_text(cred["token"])
            token.chmod(0o600)
            shutil.copy(root / "cert.pem", cfg / (name + "-ca.pem"))

        issue("observer", "agent:observe,fleet:route" if routed else "agent:observe")
        (cfg / "observer.json").write_text(
            json.dumps(
                {
                    "url": url,
                    "host": host,
                    "use_agent_api": True,
                    "discover_peers": routed,
                }
            )
        )
        if routed:
            issue("awareness", "agent:observe,fleet:route,prompt:read,transcript:read")
            settings = {"fleet": True, "pilot_until": int(time.time()) + 240}
        else:
            for kind, scope, config in [
                ("prompt", "prompt:read", "prompts.json"),
                ("reply", "transcript:read", "replies.json"),
            ]:
                issue(kind + "-" + host, "agent:observe," + scope)
                (cfg / config).write_text(
                    json.dumps({host: {"url": url, "peer_id": host}})
                )
            settings = {"hosts": [host]}
        (cfg / "awareness.json").write_text(json.dumps(settings))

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
        folder = work / "home" / ".codex" / "sessions" / "2026" / "12" / "20"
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
            if routed:
                assert digest["coverage"] == [host, "peer2"], digest
                assert [t["host"] for t in digest["threads"]] == ["peer2"]
                assert digest["pilot_until"] == settings["pilot_until"]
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
                f"PASS isolated SIDE2 TLS ({'routed' if routed else 'direct'}), real transcript resolution, read-only prompt list and CLI follow-up"
            )

        # Restart only Familiar. Exercise the opt-in path against the same
        # real disposable daemons and exact outstanding question.
        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model) as chat:
            script = Script()
            if provider:
                script.model = script.advertised = provider.model
            chat.provider = script
            chat.failure = None
            chat.questions = [question, "PLAIN-USER-FIXTURE", external, str(private)]
            threading.Thread(target=chat.serve_forever, daemon=True).start()
            base = f"http://127.0.0.1:{chat.server_port}/v1"
            settings["harness"] = {"url": base, "model": script.model}
            (cfg / "awareness.json").write_text(json.dumps(settings))
            try:
                with (
                    patch.dict(
                        ENV, FAMILIAR_MODEL=script.model, FAMILIAR_CONVERSATIONAL="true"
                    ),
                    daemon(base, root),
                ):

                    def agent(body):
                        (row,) = results(body)[0][1]["items"]
                        assert row["name"] == "Review" and row["questions"] == 1
                        return batch(call("read_agent_activity", target=row["id"]))

                    def summary(body):
                        (row,) = results(body)[-1][1]["items"]
                        assert report in row["recent_agent_statements"]
                        return finish(
                            "Review needs your input on directions.", row["id"]
                        )

                    script.plan(
                        batch(call("list_waiting_agents")),
                        agent,
                        summary,
                        batch(call("read_question", target="focus")),
                    )
                    lead = json.loads(cli("ask", "Whose work depends on me right now?"))
                    assert "Review" in lead["text"], lead
                    heard = json.loads(
                        cli(
                            "ask",
                            "Please repeat their question.",
                            "-c",
                            lead["conversation_id"],
                        )
                    )
                    assert question in heard["text"], heard
                    assert not script.steps
                    assert len(ok(admin, "prompt.list")["prompts"]) == 1
                    assert not (private / "received").read_bytes()
                    assert (
                        json.loads(cli("awareness", "traces"))["recent"][1]["reads"]
                        == 2
                    )
                    print(
                        f"PASS isolated native SIDE2 tool loop ({'routed' if routed else 'direct'}), report read and exact open question"
                    )
                    # Optional end-to-end inference. Keep the inert terminal,
                    # isolated HOME, fictional rollout and prompt, and relay
                    # checks above. Change only the model answering the calls.
                    if provider:
                        chat.provider = provider
                        provider.calls.clear()
                        active = json.loads(
                            cli("ask", "What is Review working on right now?")
                        )
                        heard = json.loads(
                            cli(
                                "ask",
                                "Read me their pending question.",
                                "-c",
                                active["conversation_id"],
                            )
                        )
                        recent = json.loads(cli("awareness", "traces"))["recent"]
                        print(
                            json.dumps(
                                {
                                    "route": "routed" if routed else "direct",
                                    "answer": active["text"],
                                    "question": heard["text"],
                                    "tools": provider.calls,
                                    "traces": recent[:2],
                                }
                            ),
                            flush=True,
                        )
                        assert (
                            "offline" in active["text"].lower()
                            and "direction" in active["text"].lower()
                        )
                        assert question in heard["text"]
                        assert (
                            recent[0]["outcome"] == "exact"
                            and recent[1]["outcome"] == "synthesis"
                        )
                        assert any(
                            step.get("reports", 0) > 0 for step in recent[1]["steps"]
                        )
                        assert not (private / "received").read_bytes()
                        assert len(ok(admin, "prompt.list")["prompts"]) == 1
                        print(
                            f"PASS {provider.model} with isolated SIDE2 ({'routed' if routed else 'direct'})"
                        )
            finally:
                chat.shutdown()
                if chat.failure:
                    raise chat.failure


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("familiar")
    parser.add_argument("source", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("--url", type=private_url)
    parser.add_argument("--model")
    args = parser.parse_args()
    if bool(args.url) != bool(args.model):
        parser.error("--url and --model must be specified together")
    live = None
    if args.url:
        from measure_harness import Provider

        live = Provider(args.url, args.model)
        live.inventory()
    sys.path.insert(0, str(args.source.resolve() / "tests"))
    for routed in (False, True):
        with tempfile.TemporaryDirectory() as temporary:
            check(
                Path(temporary),
                str(args.binary.resolve()),
                str(args.fixture.resolve()),
                routed,
                live,
            )
