"""Measure complete local Familiar extraction on fixed fictional reports.

Pass the Familiar binary as the first argument. Without --url this uses only
the local fallback rules. For an explicitly authorized model, give its
private /v1 URL and --model. The relay measures model HTTP time only.
"""

import argparse
import http.server
import json
import os
import sqlite3
import statistics
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

from awareness import AWARE, DO_NOT_COPY, Fleet, entry, setup, wait_for
from fictional_provider import inventory, private_url, transport
from smoke import ENV, Stub, daemon, request

from dispatch import session

SUITES = ("digest_cases", "digest_transfer", "digest_challenge", "digest_evaluation")
KINDS = ("progress", "decision", "open")


def measure(url, model, suites):
    cases = []
    for suite in suites:
        cases.extend(
            (suite, *v)
            for v in json.loads(Path(__file__).with_name(suite + ".json").read_text())
        )
    assert len({key for _, key, _, _ in cases}) == len(cases)
    times = []
    opener = transport()
    if url:
        inventory(opener, url, model)

    class Relay(Stub):
        def do_GET(self):
            if not url or self.path != "/v1/models":
                return self.send_error(405)
            data = inventory(opener, url, model)
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            payload = self.rfile.read(int(self.headers["Content-Length"]))
            assert url and self.path == "/v1/chat/completions"
            assert b"FAKE-TOKEN" not in payload and not any(
                s.encode() in payload for s in DO_NOT_COPY
            )
            assert "tools" not in json.loads(payload)
            req = urllib.request.Request(
                url.rstrip("/") + "/chat/completions",
                data=payload,
                headers={"Content-Type": "application/json"},
            )
            start = time.monotonic()
            with opener.open(req, timeout=15) as response:
                data = response.read(32768)
            times.append(round((time.monotonic() - start) * 1000))
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    with (
        tempfile.TemporaryDirectory() as tmp,
        Fleet() as fleet,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Relay) as relay,
    ):
        root = Path(tmp)
        origin = f"http://127.0.0.1:{relay.server_port}/v1"
        _, phone, _ = setup(root, origin, fleet, origin)
        config = {"hosts": ["stage"]}
        if url:
            config["summarizer"] = {"url": origin, "model": model}
        (root / "connectors/awareness.json").write_text(json.dumps(config))
        fleet.peers["stage"] = [
            dict(session(str(n), tag), round_id="1")
            for n, (_, tag, _, _) in enumerate(cases, 1)
        ]
        fleet.prompts["stage"] = []
        fleet.reports = {
            str(n): [entry("\n".join(lines))]
            for n, (_, _, lines, _) in enumerate(cases, 1)
        }
        for srv in (fleet, relay):
            threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            with daemon(origin, root):
                with sqlite3.connect(root / "history.db") as conn:
                    wait_for(
                        lambda: (
                            conn.execute(
                                "SELECT count(*) FROM work_threads WHERE report IS NOT NULL AND retry=0"
                            ).fetchone()[0]
                            == len(cases)
                        ),
                        180,
                    )
                data = request(AWARE, token=phone)
                rows = []
                for suite, key, lines, expected in cases:
                    # Score the latest observation in each layer. Also keep
                    # every selection so a second spurious item is visible.
                    selected = [
                        [
                            lines.index(u["text"]) + 1
                            for u in data["updates"]
                            if u["name"] == key and u["kind"] == kind
                        ]
                        for kind in KINDS
                    ]
                    got = [items[0] if items else 0 for items in selected]
                    if expected != got:
                        print("MISS", suite, key, expected, got, flush=True)
                    rows.append(
                        {
                            "case": key,
                            "suite": suite,
                            "expected": expected,
                            "actual": got,
                            "selected": selected,
                        }
                    )
                for suite in suites:
                    group = [r for r in rows if r["suite"] == suite]
                    exact = sum(r["expected"] == r["actual"] for r in group)
                    fields = sum(
                        sum(
                            x == y
                            for x, y in zip(r["actual"], r["expected"], strict=True)
                        )
                        for r in group
                    )
                    print(
                        f"{model or 'rules'} {suite} exact {exact}/{len(group)}, fields {fields}/{len(group) * 3}",
                        flush=True,
                    )
                if times:
                    print(
                        f"model calls {len(times)}, median {statistics.median(times)} ms, max {max(times)} ms"
                    )
                if url:
                    inventory(opener, url, model)
                    if len(times) != len(cases):
                        raise RuntimeError("Expected one verified model call per case")
                return {"model": model or "rules", "cases": rows, "ms": times}
        finally:
            fleet.shutdown()
            relay.shutdown()
            if fleet.failure:
                raise fleet.failure


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--url", type=private_url)
    parser.add_argument("--model")
    parser.add_argument("--out", type=Path)
    parser.add_argument(
        "--suite",
        choices=SUITES,
        action="append",
        help="Limit the run to a named fixture set. Repeat for multiple sets.",
    )
    args = parser.parse_args()
    if bool(args.url) != bool(args.model):
        parser.error("Provide both a trusted /v1 URL and a model, or neither")
    result = measure(args.url, args.model, args.suite or SUITES)
    if args.out:
        args.out.write_text(json.dumps(result, indent=2) + "\n")
