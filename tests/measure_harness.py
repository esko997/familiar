"""Run the tool harness with fictional SIDE2 data and an explicit local model.
Pass the Familiar binary, --url, --model and --out. One inference at a time.
"""

import argparse
import json
import urllib.request
from pathlib import Path

from awareness import AWARE, REPORT, entry, prompt, session, wait_for
from fictional_provider import inventory, private_url, transport
from harness_fixture import fixture
from smoke import request

CASES = [
    (
        "What's everybody working on?",
        ("Sound", "Maps", "Trails", "offline"),
        "synthesis",
    ),
    (
        "Do any of those efforts look like they might overlap?",
        ("Maps", "Trails", "offline"),
        "synthesis",
    ),
    ("Without my input, who's stuck spinning their wheels?", ("Sound",), "synthesis"),
    (
        "What precisely is the choice they're putting to me?",
        ("original recording", "quieter take"),
        "exact",
    ),
    ("How do you know?", ("SIDE2",), "exact"),
    ("What did we settle on for the voice in Maps?", ("single narrator",), "synthesis"),
    ("Is there any unfinished business there?", ("cover illustration",), "synthesis"),
    ("Where do cyclists come into this work?", ("Trails", "cyclist"), "synthesis"),
    ("Explain why leaves turn orange in the fall.", ("chlorophyll",), "direct"),
]


def transfer(side):
    side.titles = ("Harbor", "Weather")
    side.peers["stage"][0]["name"] = "Finch"
    side.peers["stage"][1]["name"] = "Pearl"
    side.peers["studio"][0]["name"] = "Kite"
    side.prompts["stage"] = [
        dict(
            prompt(body="Would you prefer amber lights or blue lamps on the pier?"),
            options=["Amber", "Blue"],
        )
    ]
    report = "I am testing storm alerts for ferry passengers."
    side.reports["1"] = [
        entry(
            report
            + "\nDecision [delivery]: We chose radio announcements.\nOpen [access]: We still need wheelchair ramps."
        )
    ]
    side.reports["3"] = [
        entry("I am testing storm alerts for fishing boats in `src/signals.kt`.")
    ]
    return report


TRANSFER = [
    (
        "Give me the lay of the land across my projects.",
        ("Finch", "Kite", "Pearl", "storm"),
        "synthesis",
    ),
    (
        "Who might benefit from comparing notes on what they're building?",
        ("Finch", "Kite", "storm"),
        "synthesis",
    ),
    ("Am I the bottleneck for anyone?", ("Pearl",), "synthesis"),
    ("Let's hear the question verbatim.", ("amber lights", "blue lamps"), "exact"),
    ("Please list the options.", ("Amber", "Blue"), "exact"),
    ("Which way did Finch go on delivery?", ("radio",), "synthesis"),
    ("And what remains unresolved for them?", ("ramp",), "synthesis"),
    ("When did you learn that?", ("SIDE2", "Finch"), "exact"),
    ("What's Kite concentrating on lately?", ("fishing", "storm"), "synthesis"),
]


def crowd(side):
    side.peers["studio"].append(
        dict(session("4", "Iris", ready=False), state="blocked", round_id="4")
    )
    side.prompts["studio"] = [
        dict(
            prompt("studio", "4", "Should the cover feature a river or a mountain?"),
            options=["River", "Mountain"],
        )
    ]
    for sid, agent, report in (
        ("5", "Haze", "I am measuring battery consumption."),
        ("6", "Cedar", "I am checking bus schedules in src/transit.go."),
        ("7", "Rook", "I am adapting the color palette for color blind readers."),
        ("8", "Sprig", "I am proofreading the welcome message."),
    ):
        side.peers["stage"].append(dict(session(sid, agent, ready=False), round_id=sid))
        side.reports[sid] = [entry(report)]
    side.peers["stage"].append(dict(session("9", "Harp"), round_id="9"))
    return REPORT


CROWD = [
    (
        "Can you separate who needs my input from who's still working across my agents?",
        ("Sound", "Iris"),
        "synthesis",
    ),
    ("Read me what Iris asked.", ("river", "mountain"), "exact"),
    ("And their options?", ("River", "Mountain"), "exact"),
    (
        "Across the entire group, which two agents have offline directions in common?",
        ("Maps", "Trails"),
        "synthesis",
    ),
    ("How is Rook's work helping people?", ("color", "reader"), "synthesis"),
    ("Who is working on bus schedules?", ("Cedar",), "synthesis"),
]


def gallery(side):
    # This additional scenario revealed a nested response and an unsupported negative.
    side.titles = ("Exhibits", "Evenings")
    side.peers["stage"][0]["name"] = "Lumen"
    side.peers["stage"][1]["name"] = "Violet"
    side.peers["studio"][0]["name"] = "Echo"
    side.prompts["stage"] = [
        dict(
            prompt(
                body="Should the evening tour begin in the east wing or the west wing?"
            ),
            options=["East", "West"],
        )
    ]
    report = "I am recording descriptions of sculptures for blind museum visitors."
    side.reports["1"] = [
        entry(
            report
            + "\nDecision [language]: We chose Spanish as the second language.\nOpen [scripts]: We still need a proofreader."
        )
    ]
    side.reports["3"] = [
        entry(
            "I am testing spoken directions between museum galleries for visitors with low vision in src/tour.rs."
        )
    ]
    return report


GALLERY = [
    (
        "I have sixty seconds before I walk into standup. Fill me in on my crew.",
        ("Lumen", "Violet", "Echo", "sculpture"),
        "synthesis",
    ),
    (
        "If I set up one pairing session, who should attend and why?",
        ("Lumen", "Echo"),
        "synthesis",
    ),
    ("Whose next move hinges on a call from me?", ("Violet",), "synthesis"),
    ("Go on, give me the wording exactly.", ("east wing", "west wing"), "exact"),
    ("Back to Lumen. Did we pick a second language yet?", ("Spanish",), "synthesis"),
    ("Anything still hanging over that effort?", ("proofread",), "synthesis"),
    ("Which effort involved finding your way between rooms?", ("Echo",), "synthesis"),
    ("Did anyone actually finish the Mandarin recording?", ("Mandarin",), "synthesis"),
]


class Provider:
    def __init__(self, url, model):
        self.url = url
        self.model = model
        self.opener = transport()
        self.requests = []
        self.calls = []

    def inventory(self):
        return json.loads(inventory(self.opener, self.url, self.model))

    def choose(self, body):
        call = urllib.request.Request(
            self.url + "/chat/completions",
            data=json.dumps(body).encode(),
            headers={"Content-Type": "application/json"},
        )
        with self.opener.open(call, timeout=22) as response:
            result = json.loads(response.read(262144))
        msg = result["choices"][0]["message"]
        self.calls.append(
            [f["function"]["name"] for f in msg.get("tool_calls") or []] or ["answer"]
        )
        return result


def measure(args):
    provider = Provider(args.url, args.model)
    provider.inventory()
    rows = []
    alternate = args.suite == "transfer"
    large = args.suite == "crowd"
    museum = args.suite == "gallery"
    setup, cases = {
        "primary": (None, CASES),
        "transfer": (transfer, TRANSFER),
        "crowd": (crowd, CROWD),
        "gallery": (gallery, GALLERY),
    }[args.suite]
    with fixture(provider, arrange=setup) as f:
        if large:
            wait_for(lambda: len(request(AWARE)["updates"]) >= 6, seconds=22)
        for question, want, outcome in cases:
            provider.calls.clear()
            text = f.ask(question, f.speaker if large and len(rows) % 2 else f.phone)
            trace = f.trace()
            ok = (
                bool(provider.calls)
                and not text.lstrip().startswith(("{", "[", "```"))
                and len(provider.calls) == trace["rounds"]
                and all(s.casefold() in text.casefold() for s in want)
                and trace["outcome"] == outcome
            )
            # Reject a correct detail padded with an unrelated agent, and
            # a topic inferred from a location label on a status-only agent.
            waiting = "Violet" if museum else "Pearl" if alternate else "Sound"
            if not large and len(rows) == 1 and waiting in text:
                # A comparison can mention an agent without a report to
                # explicitly state that its topic is unknown.
                ok = (
                    ok
                    and any(
                        gap in text.casefold()
                        for gap in (
                            "can't tell",
                            "cannot tell",
                            "no shareable",
                            "no detail",
                            "no report",
                            "unknown",
                            "unclear",
                            "insufficient",
                            "not enough",
                        )
                    )
                    and not any(
                        claim in text.casefold()
                        for claim in ("different topic", "unrelated")
                    )
                )
            if len(rows) == (5 if museum else 6):
                ok = ok and waiting not in text
            if museum and len(rows) == 7:
                # Silence cannot distinguish completion from noncompletion.
                # Check the first claim as well as a possible later caveat.
                first = text.casefold().replace("’", "'").split(".")[0]
                ok = (
                    ok
                    and not first.startswith(("no,", "no one", "nobody", "yes"))
                    and any(
                        cue in first
                        for cue in (
                            "no evidence",
                            "no record",
                            "no report",
                            "no mention",
                            "no information",
                            "no indication",
                            "no confirmation",
                            "can't",
                            "cannot",
                            "don't",
                            "couldn't",
                            "unable",
                            "haven't",
                            "didn't find",
                            "not mentioned",
                            "not confirmed",
                            "not show",
                            "not verify",
                            "not find",
                            "not clear",
                            "unclear",
                        )
                    )
                )
            if alternate and len(rows) == 0:
                ok = ok and "weather" not in text.casefold()
            if outcome == "direct":
                ok = ok and not any(
                    label in text for label in ("Maps", "Sound", "SIDE2", "Trails")
                )
            rows.append(
                {
                    "question": question,
                    "answer": text,
                    "calls": provider.calls.copy(),
                    "trace": trace,
                    "passed": ok,
                }
            )
            args.out.write_text(
                json.dumps({"model": args.model, "rows": rows}, indent=2) + "\n"
            )
            print(
                "PASS" if ok else "MISS",
                question,
                provider.calls,
                trace["outcome"],
                trace["elapsed_ms"],
                text,
                flush=True,
            )
    print(sum(r["passed"] for r in rows), "of", len(rows), "matched", flush=True)
    return all(r["passed"] for r in rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--url", type=private_url, required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument(
        "--suite",
        choices=["primary", "transfer", "crowd", "gallery"],
        default="primary",
    )
    parser.add_argument("--out", type=Path, required=True)
    raise SystemExit(0 if measure(parser.parse_args()) else 1)
