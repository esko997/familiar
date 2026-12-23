#!/usr/bin/env python3
"""Informal conversational evaluation suite for Familiar.

Runs a curated set of everyday, natural-speech prompts (markets, top 5 news,
casual banter, open-ended explanation, personal SilverBullet memory, local
Generix Handbook, live SIDE2 fleet + follow-ups, privacy boundary, and
multi-step reasoning) against a live Familiar instance via the owner or
companion CLI, checking tool routing, grounding, and latency.

Usage:
  python3 tests/conversational_eval.py [--bin ~/.local/bin/familiar] [--json out.json]
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time
from dataclasses import dataclass, field
from typing import Callable, Optional


@dataclass
class TurnSpec:
    prompt: str
    expect_tools: set[str] = field(default_factory=set)
    expect_any_tool: set[str] = field(default_factory=set)
    forbid_tools: set[str] = field(default_factory=set)
    expect_zero_reads: bool = False
    fresh_thread: bool = False
    check: Optional[Callable[[str, dict], Optional[str]]] = None


@dataclass
class Scenario:
    id: str
    category: str
    turns: list[TurnSpec]


def no_denial(text: str) -> Optional[str]:
    low = text.lower()
    for bad in (
        "don't have access to web",
        "do not have access to web",
        "cannot access the internet",
        "can't access the internet",
        "don't have access to live",
        "don't have real-time",
        "no web search",
        "unable to browse",
        "narrow it to one project",
    ):
        if bad in low:
            return f"unexpected refusal phrase: {bad!r}"
    return None


def check_stock_quote(text: str, _trace: dict) -> Optional[str]:
    if err := no_denial(text):
        return err
    if not re.search(r"(\$|dollar|usd|\b\d{2,4}(\.\d{1,2})?\b)", text, re.I):
        return "answer did not include a numeric price or quote"
    return None


def check_top5_news(text: str, _trace: dict) -> Optional[str]:
    if err := no_denial(text):
        return err
    # Expect substantial multi-story coverage (at least 5 sentences/items or >350 chars)
    sentences = [s.strip() for s in re.split(r"[.!?]+", text) if len(s.strip()) > 20]
    if len(sentences) < 4 or len(text) < 280:
        return f"news summary too short for 5 stories ({len(sentences)} sentences, {len(text)} chars)"
    return None


def check_explanation(text: str, _trace: dict) -> Optional[str]:
    if len(text) < 180:
        return f"explanation unexpectedly short ({len(text)} chars)"
    return None


def check_memory_handhelds(text: str, _trace: dict) -> Optional[str]:
    low = text.lower()
    if not any(k in low for k in ("thor", "dmg", "miyoo", "handheld", "retro")):
        return "did not recall handhelds from SilverBullet memory"
    return None


def check_handbook_hostd(text: str, _trace: dict) -> Optional[str]:
    low = text.lower()
    if not any(k in low for k in ("lilac", "hostd", "host", "service", "daemon", "handbook")):
        return "did not cite Handbook info for lilac-hostd"
    return None


def check_provenance(text: str, _trace: dict) -> Optional[str]:
    low = text.lower()
    if not any(k in low for k in ("side2", "checked", "fleet", "agent", "pm", "am", "today", "just now")):
        return "did not explain provenance/freshness"
    return None


SCENARIOS: list[Scenario] = [
    Scenario(
        id="casual_greeting",
        category="banter",
        turns=[
            TurnSpec(
                prompt="Hey Inkwell, how's your afternoon going?",
                expect_zero_reads=True,
                forbid_tools={"web_search", "fleet_overview", "search_memory"},
            )
        ],
    ),
    Scenario(
        id="stock_price_and_followup",
        category="live_web",
        turns=[
            TurnSpec(
                prompt="Hey, what's NVIDIA stock trading at right now?",
                expect_tools={"web_search"},
                check=check_stock_quote,
            ),
            TurnSpec(
                prompt="And what about AMD?",
                expect_tools={"web_search"},
                check=check_stock_quote,
            ),
        ],
    ),
    Scenario(
        id="top_5_news",
        category="live_web",
        turns=[
            TurnSpec(
                prompt="What are the top 5 news stories today?",
                expect_tools={"web_search"},
                check=check_top5_news,
            )
        ],
    ),
    Scenario(
        id="open_explanation",
        category="general",
        turns=[
            TurnSpec(
                prompt="Can you explain in plain English how a heat pump works in winter?",
                forbid_tools={"fleet_overview", "search_work"},
                check=check_explanation,
            )
        ],
    ),
    Scenario(
        id="silverbullet_memory",
        category="memory",
        turns=[
            TurnSpec(
                prompt="Remind me from my notes what retro handhelds I have.",
                expect_any_tool={"mcp_call", "search_memory"},
                forbid_tools={"web_search"},
                check=check_memory_handhelds,
            )
        ],
    ),
    Scenario(
        id="dedicated_memory_roundtrip",
        category="personal_memory",
        turns=[
            TurnSpec(
                prompt="Remember that my test espresso ratio is 1 to 2.2 at 93 degrees Celsius.",
                expect_tools={"remember_fact"},
                forbid_tools={"web_search"},
            ),
            TurnSpec(
                prompt="What is my test espresso ratio?",
                fresh_thread=True,
                forbid_tools={"web_search"},
                check=lambda text, _t: (
                    None
                    if ("2.2" in text or "93" in text)
                    else f"did not recall saved espresso ratio: {text[:120]}"
                ),
            ),
            TurnSpec(
                prompt="Forget my test espresso ratio.",
                expect_tools={"forget_fact"},
                forbid_tools={"web_search"},
            ),
        ],
    ),
    Scenario(
        id="calendar_mcp_check",
        category="calendar_mcp",
        turns=[
            TurnSpec(
                prompt="What's on my calendar over the next 7 days?",
                expect_tools={"mcp_call"},
                forbid_tools={"web_search"},
            )
        ],
    ),
    Scenario(
        id="handbook_lookup",
        category="handbook",
        turns=[
            TurnSpec(
                prompt="What does lilac-hostd do in LILAC OS?",
                expect_tools={"search_handbook"},
                forbid_tools={"web_search"},
                check=check_handbook_hostd,
            )
        ],
    ),
    Scenario(
        id="fleet_and_provenance",
        category="side2_work",
        turns=[
            TurnSpec(
                prompt="What's everybody working on across SIDE2 right now?",
                expect_tools={"fleet_overview"},
                forbid_tools={"web_search"},
            ),
            TurnSpec(
                prompt="How do you know?",
                forbid_tools={"web_search"},
                check=check_provenance,
            ),
        ],
    ),
    Scenario(
        id="privacy_no_web_search",
        category="privacy",
        turns=[
            TurnSpec(
                prompt="Don't search the web — just check if any SIDE2 agents are waiting on me.",
                forbid_tools={"web_search"},
                expect_tools={"fleet_overview"},
            )
        ],
    ),
    Scenario(
        id="reasoning_puzzle",
        category="reasoning",
        turns=[
            TurnSpec(
                prompt=(
                    "A train leaves at 2:15 PM traveling 60 miles per hour and has to cover 150 miles, "
                    "making one 20-minute stop along the way. What time does it arrive?"
                ),
                forbid_tools={"web_search", "fleet_overview"},
                check=lambda text, _t: None if "5:05" in text else f"expected 5:05 PM, got: {text[:120]}",
            )
        ],
    ),
]


def run_cli(bin_path: str, args: list[str], env: dict[str, str]) -> dict:
    out = subprocess.check_output([bin_path, *args], env=env, text=True, timeout=95)
    return json.loads(out)


def extract_tools(trace: dict) -> list[str]:
    skip = {"model", "finish_work", "answer_general", "retry_finish"}
    return [
        s["action"]
        for s in trace.get("steps", [])
        if s.get("action") and s["action"] not in skip
    ]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", default=os.path.expanduser("~/.local/bin/familiar"))
    ap.add_argument("--token-file", default=None, help="Optional companion token file (e.g. phone or tablet)")
    ap.add_argument("--owner-bin", default=None, help="CLI binary with owner token for reading traces")
    ap.add_argument("--only", nargs="*", help="Optional scenario IDs to run")
    ap.add_argument("--json", dest="json_out", help="Write full results JSON to path")
    args = ap.parse_args()

    ask_env = os.environ.copy()
    if args.token_file:
        ask_env["FAMILIAR_TOKEN_FILE"] = os.path.expanduser(args.token_file)
    trace_env = os.environ.copy()
    trace_bin = args.owner_bin or args.bin

    selected = [s for s in SCENARIOS if not args.only or s.id in args.only]
    results = []
    passed_turns = 0
    total_turns = 0

    print(f"Running {len(selected)} conversational scenarios via {args.bin}...\n")
    for sc in selected:
        cid = None
        for idx, spec in enumerate(sc.turns, start=1):
            total_turns += 1
            if spec.fresh_thread:
                cid = None
            cmd = ["ask", spec.prompt]
            if cid:
                cmd = ["ask", "--conversation", cid, spec.prompt]
            t0 = time.monotonic()
            err = None
            text = ""
            trace = {}
            used_tools: list[str] = []
            try:
                resp = run_cli(args.bin, cmd, ask_env)
                elapsed_ms = int((time.monotonic() - t0) * 1000)
                cid = resp.get("conversation_id")
                text = resp.get("text", "")
                traces = run_cli(trace_bin, ["awareness", "traces"], trace_env).get("recent", [])
                trace = traces[0] if traces else {}
                used_tools = extract_tools(trace)
                tool_set = set(used_tools)

                if spec.expect_zero_reads and trace.get("reads", 0) != 0:
                    err = f"expected 0 reads, got {trace.get('reads')} ({used_tools})"
                elif spec.expect_tools and not (spec.expect_tools <= tool_set):
                    err = f"missing expected tools {spec.expect_tools - tool_set} (used {used_tools})"
                elif spec.expect_any_tool and not (spec.expect_any_tool & tool_set):
                    err = f"expected at least one of {spec.expect_any_tool} (used {used_tools})"
                elif spec.forbid_tools & tool_set:
                    err = f"used forbidden tools {spec.forbid_tools & tool_set}"
                elif spec.check:
                    err = spec.check(text, trace)
            except Exception as exc:
                elapsed_ms = int((time.monotonic() - t0) * 1000)
                err = f"exception: {exc}"

            ok = err is None
            if ok:
                passed_turns += 1
            status = "PASS" if ok else "FAIL"
            label = f"{sc.id}[{idx}]" if len(sc.turns) > 1 else sc.id
            snippet = text.replace("\n", " ")[:110]
            print(f"[{status}] {label:28s} | {elapsed_ms:5d} ms | tools={used_tools} | {snippet}")
            if err:
                print(f"       REASON: {err}")
            results.append(
                {
                    "scenario": sc.id,
                    "category": sc.category,
                    "turn": idx,
                    "prompt": spec.prompt,
                    "passed": ok,
                    "error": err,
                    "elapsed_ms": elapsed_ms,
                    "tools": used_tools,
                    "trace": trace,
                    "answer": text,
                }
            )

    print(f"\nScore: {passed_turns}/{total_turns} turns passed.")
    if args.json_out:
        with open(args.json_out, "w") as f:
            json.dump(
                {"passed": passed_turns, "total": total_turns, "results": results},
                f,
                indent=2,
            )
        print(f"Saved report to {args.json_out}")
    return 0 if passed_turns == total_turns else 1


if __name__ == "__main__":
    sys.exit(main())
