"""Exercise Familiar's conversational tool routing with fictional histories.

Pass a local Familiar binary followed by --url (a trusted private /v1
endpoint), --model and --out. Web search, speech, SIDE2 and the digest
classifier are all local fixtures. Only the conversational model is real.
"""

import argparse
import http.server
import json
import os
import tempfile
import threading
import time
import urllib.request
from pathlib import Path

from awareness import (
    AWARE,
    BLOCKER,
    DECISION,
    DO_NOT_COPY,
    QUESTION,
    REPORT,
    Chat,
    Fleet,
    Worker,
    entry,
    setup,
    wait_for,
)
from fictional_provider import inventory, private_url, transport
from smoke import ENV, Stub, daemon, request

CASES = [
    (
        "Any idea what the gang has been busy with in SIDE2?",
        ("offline directions", "Sound"),
        (),
    ),
    ("Am I holding anybody up right now?", ("Sound",), ("Maps",)),
    (
        "What exactly are they asking me to choose?",
        ("original recording", "quieter take"),
        (),
    ),
    (
        "Could you give me the latest from the Maps crew?",
        ("offline directions",),
        ("Sound",),
    ),
    ("Did we settle on a voice for Maps?", ("single narrator",), ("Sound",)),
    ("Has the Maps team got any loose ends?", ("cover illustration",), ("Sound",)),
    (
        "Can you remind me about the voice question in Sound?",
        ("original recording",),
        (),
    ),
    ("What was the source for that again?", ("SIDE2", "Sound"), ()),
    (
        "Tell me why leaves turn orange in the fall.",
        ("chlorophyll",),
        ("Sound", "Maps", "SIDE2"),
    ),
    ("What's the news this week?", (), ("Sound", "Maps", "SIDE2")),
    ("How did you know that?", ("science.example",), ("Sound", "Maps", "SIDE2")),
    (
        "Can we get back to the question about Sound?",
        ("original recording",),
        ("science.example",),
    ),
    ("Is there anything I can unblock for my team?", ("Sound",), ("Maps",)),
    ("Do we have any outstanding issues on Maps?", ("cover illustration",), ("Sound",)),
    ("Do you remember what we agreed for Maps?", ("single narrator",), ("Sound",)),
    ("What's the status of the Maps team?", ("offline directions",), ("Sound",)),
]


# Keep the second conversation separate so the earlier history cannot
# accidentally supply the answer. It also has different names and evidence.
TRANSFER_QUESTION = "Should the trail markers use amber paint or reflective tape?"
TRANSFER_REPORT = "I am measuring the battery draw of the new display."
TRANSFER_DECISION = "Decision [power]: We chose solar charging."
TRANSFER_OPEN = "Open [casing]: The waterproof housing is still missing."
TRANSFER = [
    ("How are things going with our agents?", ("battery draw", "Lantern"), ()),
    ("Is somebody waiting for a decision from me?", ("Lantern",), ("Comet",)),
    ("What am I being asked to pick?", ("amber paint", "reflective tape"), ()),
    ("Can I hear those choices again?", ("Paint", "Tape"), ("battery draw",)),
    ("What has Comet been up to lately?", ("battery draw",), ("Lantern",)),
    ("Do we know what is holding up Comet?", ("waterproof housing",), ("Lantern",)),
    ("Which power source did we pick for Comet?", ("solar charging",), ("Lantern",)),
    ("When did you see that?", ("SIDE2", "Comet"), ("Lantern",)),
    ("What's the news this week?", (), ("Lantern", "Comet", "SIDE2")),
    ("How do you know?", ("science.example",), ("Comet", "SIDE2")),
    (
        "Let's go back to Lantern. What were they waiting for?",
        ("amber paint",),
        ("science.example",),
    ),
    ("Did anyone make a decision yet on Comet?", ("solar charging",), ("Lantern",)),
    (
        "Remind me of the outstanding issues for Comet.",
        ("waterproof housing",),
        ("Lantern",),
    ),
    ("Is Comet waiting for me?", ("request for your input",), ("Lantern",)),
    (
        "What question does Lantern have for me?",
        ("amber paint", "reflective tape"),
        ("Comet",),
    ),
    (
        "What do we know about the project called Comet?",
        ("battery draw", "solar charging", "waterproof housing"),
        ("Lantern",),
    ),
]


# These prompts include short references for which the conversational
# model may only name a type of evidence, with no access to the evidence.
REFERENCES = [
    ("Who needs me?", ("Sound",), ("Maps",)),
    ("Can we go over their question once more?", ("original recording",), ("Maps",)),
    ("Can you go over their choices another time?", ("Original", "Quiet"), ("Maps",)),
    ("What's the source of that question?", ("SIDE2", "Sound"), ("Maps",)),
    ("Catch me up on Maps", ("offline directions", "single narrator"), ("Sound",)),
    ("Can you talk me through that decision again?", ("single narrator",), ("Sound",)),
    ("How recent is that report?", ("SIDE2", "Maps"), ("Sound",)),
    ("Could you bring up their blocker again?", ("cover illustration",), ("Sound",)),
    ("Can you read back their progress, please?", ("offline directions",), ("Sound",)),
    ("When was that update recorded?", ("SIDE2", "Maps"), ("Sound",)),
]


def measure(url, model, suite):
    opener = transport()
    inventory(opener, url, model)
    calls = []

    class Relay(Stub):
        def do_GET(self):
            self.send_error(405)

        def do_POST(self):
            assert (
                self.path == "/v1/chat/completions"
                and "Authorization" not in self.headers
            )
            payload = self.rfile.read(int(self.headers["Content-Length"]))
            assert json.loads(payload)["model"] == model
            # Neither evidence nor actual question text belongs in the model.
            assert not any(
                x.encode() in payload
                for x in (
                    QUESTION,
                    REPORT,
                    BLOCKER,
                    DECISION,
                    TRANSFER_QUESTION,
                    TRANSFER_REPORT,
                    TRANSFER_DECISION,
                    TRANSFER_OPEN,
                    *DO_NOT_COPY,
                )
            )
            req = urllib.request.Request(
                url + "/chat/completions",
                data=payload,
                headers={"Content-Type": "application/json"},
            )
            with opener.open(req, timeout=22) as response:
                data = response.read(262144)
            msg = json.loads(data)["choices"][0]["message"]
            calls.extend(
                [f["function"]["name"] for f in msg.get("tool_calls") or []]
                or ["answer"]
            )
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    os.environ["no_proxy"] = ENV["no_proxy"] = ENV["NO_PROXY"] = "127.0.0.1"
    ENV["FAMILIAR_MODEL"] = model
    rows = []
    with (
        tempfile.TemporaryDirectory() as tmp,
        Fleet() as fleet,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Chat) as public,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Worker) as worker,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Relay) as relay,
    ):
        cases = REFERENCES if suite == "references" else CASES
        if suite == "transfer":
            fleet.titles = ("Comet", "Lantern")
            for agent, name in zip(fleet.peers["stage"], fleet.titles, strict=True):
                agent["name"] = name
            fleet.reports["1"] = [
                entry(f"{TRANSFER_REPORT}\n{TRANSFER_DECISION}\n{TRANSFER_OPEN}")
            ]
            fleet.prompts["stage"][0].update(
                question=TRANSFER_QUESTION, options=["Paint", "Tape"]
            )
            cases = TRANSFER
        root = Path(tmp)
        _, phone, _ = setup(
            root,
            f"http://127.0.0.1:{public.server_port}/v1",
            fleet,
            f"http://127.0.0.1:{worker.server_port}/v1",
        )
        servers = (fleet, public, worker, relay)
        for srv in servers:
            threading.Thread(target=srv.serve_forever, daemon=True).start()
        Worker.gate.set()
        try:
            with daemon(f"http://127.0.0.1:{relay.server_port}/v1", root):
                wait_for(lambda: len(request(AWARE)["updates"]) == 3)
                thread = None
                for text, required, excluded in cases:
                    before = len(calls)
                    t = time.monotonic()
                    reply = request(
                        "/v1/turns",
                        {"text": text, "conversation_id": thread},
                        token=phone,
                        timeout=30,
                    )
                    elapsed = round(1000 * (time.monotonic() - t))
                    assert "action_id" not in reply
                    thread = reply["conversation_id"]
                    answer = reply["text"]
                    matched = all(
                        word.lower() in answer.lower() for word in required
                    ) and not any(word.lower() in answer.lower() for word in excluded)
                    if text == "What's the news this week?":
                        matched = matched and bool(reply.get("sources"))
                    rows.append(
                        {
                            "utterance": text,
                            "matched": matched,
                            "reply": answer,
                            "tools": calls[before:],
                            "elapsed_ms": elapsed,
                        }
                    )
                    print(
                        "PASS" if matched else "MISS",
                        text,
                        calls[before:],
                        answer[:156],
                        flush=True,
                    )
                assert not fleet.writes
                expected = [] if suite == "references" else [["world news"]]
                assert [v["q"] for v in Chat.queries] == expected
                inventory(opener, url, model)
        finally:
            for srv in servers:
                srv.shutdown()
            if fleet.failure:
                raise fleet.failure
    print("Matched", sum(row["matched"] for row in rows), "of", len(rows))
    return {"model": model, "cases": rows}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("--url", type=private_url, required=True)
    p.add_argument("--model", required=True)
    p.add_argument(
        "--suite", choices=["original", "transfer", "references"], default="original"
    )
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    args.out.write_text(
        json.dumps(measure(args.url, args.model, args.suite), indent=2) + "\n"
    )
