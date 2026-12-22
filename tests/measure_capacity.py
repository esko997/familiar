"""Measure a short streamed reply alone and alongside up to three digest requests.

Explicit private Qwen4 endpoint and idle provider required. No Familiar, SIDE2,
speech, credentials or real conversation data are involved in this benchmark.
"""

import argparse
import concurrent.futures
import json
import statistics
import threading
import time
import urllib.request
from pathlib import Path

from fictional_provider import private_url, transport

MODEL = "qwen4-35b-a3b-avalon"
QUESTIONS = [
    "Why do maple leaves turn orange in autumn?",
    "How does a sundial tell time?",
    "What causes a rainbow to appear?",
    "Why is the moon sometimes visible in the afternoon?",
    "Why does the sound of a train change as it goes by?",
    "How does a cat use its whiskers?",
    "How can a telescope see things so far away?",
    "Why are so many flowers brightly colored?",
]
REPORTS = [
    [
        "We chose a single narrator.",
        "I am mixing two versions of the first scene.",
        "We need a decision on the ending.",
    ],
    [
        "The first route worked offline.",
        "The detour is blocked by a closed bridge.",
        "We could test another path next week.",
    ],
    [
        "The agenda is ready.",
        "I am waiting for the final guest list.",
        "The team decided to use the west hall.",
    ],
]


def ready_for_speech(text):
    # Mirror spoken::boundary so a fast first token alone cannot mask a
    # long wait for a speakable sentence.
    raw = text.encode()
    for i in range(38, min(len(raw) - 1, 216)):
        if raw[i] not in b".!?" or not raw[i + 1 : i + 2].isspace():
            continue
        if raw[i] == ord("."):
            word = raw[:i].split()[-1]
            if (
                len(word) <= 1
                or b"." in word
                or word in b"Dr Ms Mr Mrs Prof St Jr Sr vs e.g i.e".split()
            ):
                continue
        return True
    return False


def measure(url, rounds):
    opener = transport()

    def get(path):
        with opener.open(url.removesuffix("/v1") + path, timeout=5) as stream:
            return json.loads(stream.read(256 * 1024))

    def verify():
        if [m["id"] for m in get("/v1/models")["data"]] != [MODEL]:
            raise RuntimeError("Expected the Qwen4 Avalon endpoint")
        # Do not log or store any other request, even if the server is busy.
        deadline = time.monotonic() + 4
        while True:
            slots = get("/slots")
            if len(slots) >= 4 and not any(s["is_processing"] for s in slots):
                return len(slots)
            if time.monotonic() >= deadline:
                raise RuntimeError("Four idle slots required")
            # A streaming server may publish the last token just before it
            # releases the corresponding slot.
            time.sleep(0.15)

    count = verify()
    selector = (
        Path(__file__).resolve().parents[1]
        / "src"
        / "server"
        / "awareness"
        / "selector.json"
    ).read_text()

    def run(index, load, cycle, barrier):
        if index:
            body = json.loads(selector)
            body["max_tokens"] = 112
            body["messages"].append(
                {
                    "role": "user",
                    "content": json.dumps(REPORTS[(index + cycle) % len(REPORTS)]),
                }
            )
        else:
            body = {
                "messages": [
                    {
                        "role": "system",
                        "content": "Give a spoken answer in two short clear sentences. No markdown or preamble.",
                    },
                    {"role": "user", "content": QUESTIONS[cycle % len(QUESTIONS)]},
                ],
                "stream": True,
                "temperature": 0,
                "max_tokens": 80,
            }
        body.update(model=MODEL, chat_template_kwargs={"enable_thinking": False})
        req = urllib.request.Request(
            url + "/chat/completions",
            data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json"},
        )
        barrier.wait(timeout=4)
        start = time.monotonic()
        first = None
        sentence = None
        text = ""
        with opener.open(req, timeout=15) as stream:
            if index:
                response = json.loads(stream.read(32768))
                labels = json.loads(response["choices"][0]["message"]["content"])[
                    "labels"
                ]
                assert len(labels) == 3 and set(labels) <= {
                    "work",
                    "skip",
                    "choice",
                    "waiting",
                }
            else:
                for line in stream:
                    if not line.startswith(b"data:"):
                        continue
                    item = line[5:].strip()
                    if item == b"[DONE]":
                        break
                    choices = json.loads(item).get("choices", [])
                    if choices and choices[0]["delta"].get("content"):
                        if first is None:
                            first = time.monotonic()
                        text += choices[0]["delta"]["content"]
                        if sentence is None and ready_for_speech(text):
                            sentence = time.monotonic()
                assert first is not None
        end = time.monotonic()
        return {
            "background": load,
            "request": index,
            "cycle": cycle,
            "first_ms": round(1000 * (first - start)) if first else None,
            "speakable_ms": round(1000 * ((sentence or end) - start))
            if not index
            else None,
            "elapsed_ms": round(1000 * (end - start)),
        }

    rows = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        # Warm-up excluded. Rotate ordering between rounds. Each condition
        # gets the same utterances and the same set of short fictional reports.
        run(0, 0, -1, threading.Barrier(1))
        run(1, 1, -1, threading.Barrier(1))
        for cycle in range(rounds):
            for n in range(4):
                load = (n + cycle) % 4
                verify()
                start = threading.Barrier(load + 1)
                tasks = [
                    pool.submit(run, i, load, cycle, start) for i in range(load + 1)
                ]
                rows.extend(t.result() for t in tasks)
    verify()
    summaries = []
    for load in range(4):
        group = [r for r in rows if r["background"] == load and not r["request"]]
        times = [r["first_ms"] for r in group]
        summary = {
            "background": load,
            "n": len(group),
            "first_ms": statistics.median(times),
            "max_first_ms": max(times),
            "speakable_ms": statistics.median(r["speakable_ms"] for r in group),
            "reply_ms": statistics.median(r["elapsed_ms"] for r in group),
        }
        summaries.append(summary)
        print(summary, flush=True)
    return {"model": MODEL, "slots": count, "summary": summaries, "observations": rows}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", required=True, type=private_url)
    parser.add_argument("--rounds", type=int, choices=[4, 8], default=8)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    outcome = measure(args.url.rstrip("/"), args.rounds)
    args.out.write_text(json.dumps(outcome, indent=2) + "\n")
