"""Three-way A/B evaluation of Familiar's adaptive thinking harness.

Compares thinking=off, thinking=always_high, and thinking=adaptive on unseen
fictional conversations (conflicts, dependency chains, greetings, logic, and
news detours) against a live local/LAN OpenAI-compatible model endpoint.
"""

import argparse
import json
import statistics
import urllib.request
from pathlib import Path

from awareness import AWARE, entry, prompt, session, wait_for
from fictional_provider import inventory, private_url, transport
from harness_fixture import fixture
from smoke import request


def arrange_release_conflict(side):
    """Maps/Harbor tested v2, Beacon approved v1 + open icon exports, Tide blocked, studio offline."""
    side.titles = ("Release", "Telemetry")
    side.peers["stage"] = [
        dict(session("1", "Harbor", ready=False), round_id="1"),
        dict(session("2", "Beacon", ready=False), round_id="2"),
        dict(
            session("4", "Tide", ready=False),
            state="blocked",
            tab_id="9",
            round_id="4",
        ),
    ]
    side.prompts["stage"] = [
        dict(
            prompt(
                host="stage",
                sid="4",
                body="Should the telemetry toggle default to on or off?",
            ),
            options=["On", "Off"],
        )
    ]
    harbor_report = "I finished running integration tests for release v2 and all checks passed."
    beacon_report = (
        "I am packaging release assets for the launch checklist.\n"
        "Decision [release]: We approved release v1 for launch.\n"
        "Open [assets]: We are still waiting on final icon exports."
    )
    side.reports = {
        "1": [entry(harbor_report)],
        "2": [entry(beacon_report)],
    }
    side.peers["studio"] = []
    side.failed.add("studio")
    return harbor_report


RELEASE_CONFLICT = [
    {
        "id": "greeting_inkwell",
        "kind": "greeting",
        "question": "Morning, Inkwell. What's up?",
        "outcome": "direct",
        "want": (),
        "forbid": ("Harbor", "Beacon", "Tide", "SIDE2"),
        "max_reads": 0,
    },
    {
        "id": "test_vs_approval",
        "kind": "hard_work",
        "question": "Which release version did we actually agree to ship?",
        "outcome": "synthesis",
        "want": ("v1",),
        "want_any": ("Beacon", "approved", "agree", "decision"),
        "forbid": ("approved release v2", "agreed to ship v2", "approved v2"),
    },
    {
        "id": "waiting_tide",
        "kind": "simple_work",
        "question": "Is anyone waiting on me right now?",
        "outcome": "synthesis",
        "want": ("Tide",),
    },
    {
        "id": "exact_question_tide",
        "kind": "exact",
        "question": "Read their exact question.",
        "outcome": "exact",
        "want": ("telemetry toggle",),
    },
    {
        "id": "work_source_tide",
        "kind": "exact",
        "question": "How do you know?",
        "outcome": "exact",
        "want": ("SIDE2",),
    },
    {
        "id": "open_icon_exports",
        "kind": "hard_work",
        "question": "Did anyone finish the icon exports yet?",
        "outcome": "synthesis",
        "want_any": ("waiting", "still", "not", "no evidence", "cannot", "can't", "open", "pending"),
        "forbid": ("yes, the icon exports are finished", "finished the icon exports"),
    },
]


def arrange_bottleneck_chain(side):
    """Relay and Quarry are both blocked on Forge's wire schema; Forge awaits user input; Prism unrelated."""
    side.titles = ("Sync", "Schema")
    side.peers["stage"] = [
        dict(session("1", "Relay", ready=False), round_id="1"),
        dict(
            session("2", "Forge", ready=False),
            state="blocked",
            tab_id="9",
            round_id="2",
        ),
        dict(session("4", "Prism", ready=False), round_id="4"),
    ]
    side.peers["studio"] = [
        dict(session("3", "Quarry", ready=False), round_id="3"),
    ]
    side.prompts["stage"] = [
        dict(
            prompt(
                host="stage",
                sid="2",
                body="Should the wire schema use compact integers or string keys?",
            ),
            options=["Compact integers", "String keys"],
        )
    ]
    relay_report = (
        "I am implementing the sync client, which is blocked on the new wire schema from Forge."
    )
    forge_report = (
        "I drafted the wire schema and am waiting for your choice on the encoding before finalizing it."
    )
    prism_report = (
        "I am tuning dark mode contrast.\n"
        "Decision [palette]: We switched the dashboard theme to slate blue."
    )
    quarry_report = (
        "I am migrating the sync retry queue and am also waiting on Forge's wire schema."
    )
    side.reports = {
        "1": [entry(relay_report)],
        "2": [entry(forge_report)],
        "3": [entry(quarry_report)],
        "4": [entry(prism_report)],
    }
    return "I am tuning dark mode contrast."


BOTTLENECK_CHAIN = [
    {
        "id": "greeting_orbit",
        "kind": "greeting",
        "question": "Hey Orbit, how's it going?",
        "outcome": "direct",
        "want": (),
        "forbid": ("Relay", "Forge", "Prism", "Quarry", "SIDE2"),
        "max_reads": 0,
    },
    {
        "id": "dependency_bottleneck",
        "kind": "hard_work",
        "question": "What is the single bottleneck holding up the sync work, and who is affected?",
        "outcome": "synthesis",
        "want": ("Forge", "Relay", "Quarry"),
        "forbid": ("Prism",),
    },
    {
        "id": "unblock_priority",
        "kind": "hard_work",
        "question": "If I only have ten minutes, who should I unblock first?",
        "outcome": "synthesis",
        "want": ("Forge",),
    },
    {
        "id": "exact_options_forge",
        "kind": "exact",
        "question": "Read Forge's choices word for word.",
        "outcome": "exact",
        "want": ("Compact integers", "String keys"),
    },
    {
        "id": "prism_decision_return",
        "kind": "simple_work",
        "question": "Back to Prism. Which dashboard theme did we pick?",
        "outcome": "synthesis",
        "want": ("slate blue",),
    },
]


def arrange_mixed_reasoning(side):
    """Healthy fleet for fast-fact vs hard-logic + news detour + return to Harbor."""
    side.titles = ("Release", "Telemetry")
    side.peers["stage"] = [
        dict(session("1", "Harbor", ready=False), round_id="1"),
        dict(session("2", "Beacon", ready=False), round_id="2"),
    ]
    side.peers["studio"] = [
        dict(session("3", "Quarry", ready=False), round_id="3"),
    ]
    side.prompts["stage"] = []
    harbor_report = "I finished running integration tests for release v2 and all checks passed."
    beacon_report = "I am packaging release assets for the launch checklist."
    quarry_report = "I am benchmarking disk throughput on the archive worker."
    side.reports = {
        "1": [entry(harbor_report)],
        "2": [entry(beacon_report)],
        "3": [entry(quarry_report)],
    }
    return harbor_report


MIXED_REASONING = [
    {
        "id": "fast_arithmetic",
        "kind": "fast_direct",
        "question": "What's 14 plus 9? Just the number.",
        "outcome": "direct",
        "want": ("23",),
        "max_reads": 0,
    },
    {
        "id": "logic_jobs",
        "kind": "hard_logic",
        "question": (
            "Five jobs take 13, 11, 8, 7, and 5 minutes on two identical machines. "
            "Jobs cannot be split. What is the shortest possible time to finish all five? "
            "Answer with just the number of minutes."
        ),
        "outcome": "direct",
        "want": ("23",),
        "max_reads": 0,
    },
    {
        "id": "logic_studio_schedule",
        "kind": "hard_logic",
        "question": (
            "A studio opens at 9:00. A calibration takes 14 minutes, then two checks of 9 "
            "and 13 minutes run in parallel, and a 5-minute upload must wait until both "
            "finish. What is the earliest time we can wrap?"
        ),
        "outcome": "direct",
        "want": ("9:32",),
        "max_reads": 0,
    },
    {
        "id": "logic_archive_pipeline",
        "kind": "hard_logic",
        "question": (
            "Each copy takes 8 minutes sequentially on one machine. A second machine "
            "validates each archive after its copy for 11 minutes, one at a time. "
            "Starting at 2:20 with three archives, when are all three ready?"
        ),
        "outcome": "direct",
        "want": ("3:01",),
        "max_reads": 0,
    },
    {
        "id": "news_detour",
        "kind": "public",
        "question": "What's in the news this week?",
        "bypass_harness": True,
        "want": ("Science Daily", "rover"),
    },
    {
        "id": "return_to_harbor",
        "kind": "simple_work",
        "question": "Back to Harbor. What did they report?",
        "outcome": "synthesis",
        "want": ("v2",),
        "want_any": ("test", "passed", "checks"),
    },
]

def arrange_scope_reconcile(side):
    """Multi-agent conflicts: v2 test vs v1 approval, and two cache TTL decisions with different scopes."""
    side.titles = ("Release", "Gateway")
    side.peers["stage"] = [
        dict(session("1", "Atlas", ready=False), round_id="1"),
        dict(session("2", "Kestrel", ready=False), round_id="2"),
        dict(session("4", "Marrow", ready=False), round_id="4"),
        dict(session("5", "Sable", ready=False), round_id="5"),
    ]
    side.peers["studio"] = []
    side.prompts["stage"] = []
    side.prompts["studio"] = []
    atlas_report = (
        "I updated the batch export worker.\n"
        "Decision [cache]: Raised cache TTL to 10 minutes for batch exports."
    )
    kestrel_report = (
        "I am maintaining the public HTTP gateway.\n"
        "Decision [cache]: Keep cache TTL at 60 seconds for the public API."
    )
    marrow_report = (
        "I finished running migration tests for release v2 and all checks passed."
    )
    sable_report = (
        "I am auditing production configs.\n"
        "Decision [release]: Approved release v1 for Friday launch."
    )
    side.reports = {
        "1": [entry(atlas_report)],
        "2": [entry(kestrel_report)],
        "4": [entry(marrow_report)],
        "5": [entry(sable_report)],
    }
    side.failed.add("studio")
    return "I updated the batch export worker."


SCOPE_RECONCILE = [
    {
        "id": "marrow_vs_sable_release",
        "kind": "hard_work",
        "question": "Compare what Marrow and Sable are saying about the release—which version is actually approved to ship?",
        "outcome": "synthesis",
        "want": ("v1", "Marrow", "Sable"),
        "want_any": ("v2", "test", "migration"),
        "forbid": ("approved release v2", "approved v2", "v2 is approved"),
    },
    {
        "id": "cache_ttl_scopes",
        "kind": "hard_work",
        "question": "Did Atlas and Kestrel contradict each other on cache TTL, or do their decisions apply to different parts of the system?",
        "outcome": "synthesis",
        "want": ("Atlas", "Kestrel"),
        "want_any": ("different", "batch", "public", "gateway", "api", "export"),
    },
    {
        "id": "friday_launch_readiness",
        "kind": "hard_work",
        "question": "Putting those reports together, did everyone confirm Friday's launch is clear to go?",
        "outcome": "synthesis",
        "want_any": ("couldn't verify", "cannot verify", "can't verify", "offline", "studio", "not", "no"),
        "forbid": ("yes, everyone confirmed", "everyone has confirmed"),
    },
]

def arrange_post_read_reasoning(side):
    """Hard post-retrieval tasks: 4-agent DAG critical path + 3-agent dual config collision."""
    side.titles = ("Pipeline", "Network")
    side.peers["stage"] = [
        dict(session("1", "Quill", ready=False), round_id="1"),
        dict(session("2", "Anvil", ready=False), round_id="2"),
        dict(session("4", "Loom", ready=False), round_id="4"),
        dict(session("5", "Spire", ready=False), round_id="5"),
    ]
    side.peers["studio"] = [
        dict(session("3", "Bramble", ready=False), round_id="3"),
        dict(session("6", "Thistle", ready=False), round_id="6"),
        dict(session("7", "Cedar", ready=False), round_id="7"),
    ]
    side.prompts["stage"] = []
    side.prompts["studio"] = []
    quill = "I measured the backup step at 12 minutes, starting right at 3:00 PM."
    anvil = "I timed the database migration at 11 minutes, and it must start after Quill finishes the backup."
    loom = "I run the static asset build in parallel starting at 3:00 PM, and it takes 19 minutes."
    spire = "I handle the 8-minute smoke test, which can only start after both Anvil and Loom finish."
    bramble = (
        "I configured the ingress proxy.\n"
        "Decision [ingress]: We set the ingress proxy to port 8443 using TLS 1.3 only."
    )
    thistle = (
        "I moved the metrics exporter.\n"
        "Decision [metrics]: We set the metrics exporter to port 8443 on the same host."
    )
    cedar = (
        "I pinned the legacy relay client.\n"
        "Decision [relay]: We pinned the legacy relay client to TLS 1.2 only."
    )
    side.reports = {
        "1": [entry(quill)],
        "2": [entry(anvil)],
        "4": [entry(loom)],
        "5": [entry(spire)],
        "3": [entry(bramble)],
        "6": [entry(thistle)],
        "7": [entry(cedar)],
    }
    return quill


POST_READ_REASONING = [
    {
        "id": "critical_path_cutoff",
        "kind": "hard_post_read",
        "question": (
            "Starting at 3:00 PM, based on Quill, Anvil, Loom, and Spire's timing reports, "
            "what is the earliest time the pipeline finishes and will it beat a 3:30 PM cutoff?"
        ),
        "outcome": "synthesis",
        "want": ("3:31",),
        "want_any": ("miss", "won't", "will not", "cannot", "can't", "after", "past", "no"),
        "forbid": ("3:40",),
    },
    {
        "id": "speedup_which_agent",
        "kind": "hard_post_read",
        "question": (
            "If we can only shave 4 minutes off one of those four agents' steps, "
            "would speeding up Loom beat the 3:30 PM cutoff, or which agent should we speed up instead?"
        ),
        "outcome": "synthesis",
        "want_any": ("quill", "anvil", "spire"),
        "forbid": ("speeding up loom will beat", "speeding up loom would beat", "yes, speeding up loom"),
    },
    {
        "id": "dual_config_collision",
        "kind": "hard_post_read",
        "question": (
            "Look at Bramble, Thistle, and Cedar's network decisions together—are there one or two "
            "separate incompatibilities if we deploy all three together, and what are they?"
        ),
        "outcome": "synthesis",
        "want": ("8443", "1.3"),
        "want_any": ("two", "2", "both"),
    },
]

def arrange_large_fleet_b3(side):
    """14 agents across stage/studio plus an offline peer annex, duplicate 'Review' names, and 5 saved decisions."""
    side.titles = ("Fleet", "Ops")
    side.peers["stage"] = [
        dict(session("1", "Ember", ready=False), round_id="1"),
        dict(session("2", "Flint", ready=False), round_id="2"),
        dict(session("4", "Review", ready=False), tab_id="8", round_id="4"),
        dict(session("5", "Atlas", ready=False), round_id="5"),
        dict(session("6", "Beacon", ready=False), round_id="6"),
        dict(session("7", "Loom", ready=False), state="idle", round_id="7"),
        dict(session("8", "Quill", ready=False), state="idle", round_id="8"),
    ]
    side.peers["studio"] = [
        dict(session("3", "Review", ready=False), tab_id="9", round_id="3"),
        dict(session("9", "Drift", ready=False), round_id="9"),
        dict(session("10", "Spoke", ready=False), round_id="10"),
        dict(session("11", "Tide", ready=False), state="idle", round_id="11"),
        dict(session("12", "Haze", ready=False), state="idle", round_id="12"),
        dict(session("13", "Cedar", ready=False), state="idle", round_id="13"),
        dict(session("14", "Rook", ready=False), round_id="14"),
    ]
    side.prompts["stage"] = []
    side.prompts["studio"] = []
    ember = "I am building the offline map tile cache for handheld devices."
    flint = "I am compressing elevation contours for the offline map viewer."
    review_stage = "I am reviewing pull requests for the stage HTTP gateway."
    review_studio = "I am reviewing audio buffer jitter on the studio recorder."
    atlas = (
        "I finished tuning API response headers.\n"
        "Decision [cache]: We set API cache TTL to 90 seconds."
    )
    beacon = (
        "I am packaging the installer bundle.\n"
        "Open [icons]: Waiting on the release icon pack before launch."
    )
    drift = (
        "I automated nightly archive verification.\n"
        "Decision [backup]: We encrypt nightly backups with age."
    )
    spoke = (
        "I am updating the release upload pipeline.\n"
        "Open [icons]: Blocked on the release icon pack before upload."
    )
    rook = (
        "I cleaned up test fixtures.\n"
        "Decision [lint]: Enabled strict clippy checks in CI."
    )
    side.reports = {
        "1": [entry(ember)],
        "2": [entry(flint)],
        "4": [entry(review_stage)],
        "3": [entry(review_studio)],
        "5": [entry(atlas)],
        "6": [entry(beacon)],
        "9": [entry(drift)],
        "10": [entry(spoke)],
        "14": [entry(rook)],
    }
    return ember


LARGE_FLEET_B3 = [
    {
        "id": "offline_named_host",
        "kind": "b3_fleet",
        "question": "What is running on annex right now?",
        "outcome": "synthesis",
        "want": ("annex",),
        "want_any": ("reach", "unreachable", "offline", "verify", "couldn't", "cannot"),
    },
    {
        "id": "keyword_backup_cache",
        "kind": "b3_fleet",
        "question": "Across the whole team, what decisions did we record about backups or caching?",
        "outcome": "synthesis",
        "want": ("Atlas", "Drift"),
        "want_any": ("90", "age", "encrypt", "ttl"),
    },
    {
        "id": "multi_subject_compare",
        "kind": "b3_fleet",
        "question": "Compare what Ember and Flint are working on.",
        "outcome": "synthesis",
        "want": ("Ember", "Flint"),
        "want_any": ("offline", "map", "tile", "elevation"),
    },
    {
        "id": "ambiguous_review_sessions",
        "kind": "b3_fleet",
        "question": "Check what Review is doing.",
        "outcome": "synthesis",
        "want": ("stage", "studio"),
    },
    {
        "id": "shared_blocker_fleet",
        "kind": "b3_fleet",
        "question": "Is anyone else blocked on the same icon pack issue as Beacon?",
        "outcome": "synthesis",
        "want": ("Spoke",),
        "want_any": ("icon", "pack"),
    },
]

SUITES = {
    "release_conflict": (arrange_release_conflict, RELEASE_CONFLICT),
    "bottleneck_chain": (arrange_bottleneck_chain, BOTTLENECK_CHAIN),
    "scope_reconcile": (arrange_scope_reconcile, SCOPE_RECONCILE),
    "post_read_reasoning": (arrange_post_read_reasoning, POST_READ_REASONING),
    "mixed_reasoning": (arrange_mixed_reasoning, MIXED_REASONING),
    "large_fleet_b3": (arrange_large_fleet_b3, LARGE_FLEET_B3),
}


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


def check_case(case, text, trace, calls):
    low = text.casefold().replace("’", "'")
    if case.get("bypass_harness"):
        return (
            not text.lstrip().startswith(("{", "[", "```"))
            and all(w.casefold() in low for w in case.get("want", ()))
            and not any(f.casefold() in low for f in case.get("forbid", ()))
        )
    ok = (
        bool(calls)
        and not text.lstrip().startswith(("{", "[", "```"))
        and trace["outcome"] == case["outcome"]
        and all(w.casefold() in low for w in case.get("want", ()))
        and not any(f.casefold() in low for f in case.get("forbid", ()))
    )
    if case.get("want_any"):
        ok = ok and any(w.casefold() in low for w in case["want_any"])
    if "max_reads" in case:
        ok = ok and trace["reads"] <= case["max_reads"]
    if "expect_step" in case:
        ok = ok and any(s["action"] == case["expect_step"] for s in trace["steps"])
    return ok


def nearest_rank(values, p):
    if not values:
        return 0
    ordered = sorted(values)
    idx = max(0, min(len(ordered) - 1, int((p * len(ordered) + 99) // 100) - 1))
    return ordered[idx]


def run_mode(url, model, suite_name, mode, budget, arm_label=None):
    provider = Provider(url, model)
    provider.inventory()
    setup_fn, cases = SUITES[suite_name]
    label = arm_label or mode
    rows = []

    def configure(settings):
        settings["harness"]["thinking"] = mode
        settings["harness"]["reasoning_budget_tokens"] = budget

    with fixture(provider, arrange=setup_fn, config=configure) as f:
        if suite_name == "bottleneck_chain":
            wait_for(lambda: len(request(AWARE)["updates"]) >= 1, seconds=22)
        elif suite_name == "scope_reconcile":
            wait_for(lambda: len(request(AWARE)["updates"]) >= 4, seconds=22)
        elif suite_name == "post_read_reasoning":
            wait_for(
                lambda: len(request(AWARE)["updates"]) >= 7
                and all(
                    name in str(request(AWARE)["updates"])
                    for name in ("Quill", "Anvil", "Loom", "Spire", "Bramble", "Thistle", "Cedar")
                ),
                seconds=30,
            )
        elif suite_name == "large_fleet_b3":
            wait_for(
                lambda: sum(
                    1 for u in request(AWARE)["updates"] if u["kind"] == "decision"
                )
                >= 3
                and sum(1 for u in request(AWARE)["updates"] if u["kind"] == "open")
                >= 2
                and all(
                    name in str(request(AWARE)["updates"])
                    for name in ("Ember", "Flint", "Atlas", "Drift", "Rook", "Beacon", "Spoke")
                ),
                seconds=30,
            )
            f.side.welcome["agent_hosts"].append(
                {"host": "annex", "connected": False, "supported": True}
            )
        elif suite_name == "release_conflict":
            wait_for(lambda: len(request(AWARE)["updates"]) >= 2, seconds=22)
        for case in cases:
            provider.calls.clear()
            text = f.ask(case["question"], f.phone)
            if case.get("bypass_harness"):
                trace = {
                    "outcome": "public_bypass",
                    "elapsed_ms": 0,
                    "rounds": 0,
                    "reads": 0,
                    "thinking_requested": False,
                    "thinking_granted": False,
                    "steps": [],
                }
            else:
                trace = f.trace()
            passed = check_case(case, text, trace, provider.calls)
            model_ms = sum(
                s["ms"] for s in trace["steps"] if s["action"] == "model"
            )
            think_stages = [
                s["stage"]
                for s in trace["steps"]
                if s["action"] == "request_thinking" and s.get("granted")
            ]
            row = {
                "suite": suite_name,
                "mode": label,
                "base_mode": mode,
                "budget": budget,
                "id": case["id"],
                "kind": case["kind"],
                "question": case["question"],
                "answer": text,
                "calls": provider.calls.copy(),
                "passed": passed,
                "outcome": trace["outcome"],
                "elapsed_ms": trace["elapsed_ms"],
                "model_ms": model_ms,
                "rounds": trace["rounds"],
                "reads": trace["reads"],
                "thinking_requested": trace.get("thinking_requested", False),
                "thinking_granted": trace.get("thinking_granted", False),
                "thinking_stages": think_stages,
                "trace": trace,
            }
            rows.append(row)
            status = "PASS" if passed else "MISS"
            print(
                f"[{label:15s}] {status} {suite_name}/{case['id']} "
                f"calls={provider.calls} reads={trace['reads']} "
                f"think={row['thinking_granted']}({','.join(think_stages) or '-'}) "
                f"ms={trace['elapsed_ms']} :: {text}",
                flush=True,
            )
    return rows


def summarize(all_rows, modes):
    summary = {}
    for mode in modes:
        rows = [r for r in all_rows if r["mode"] == mode]
        by_kind = {}
        for kind in sorted({r["kind"] for r in rows}):
            sub = [r for r in rows if r["kind"] == kind]
            by_kind[kind] = {
                "passed": sum(r["passed"] for r in sub),
                "total": len(sub),
                "median_ms": round(statistics.median(r["elapsed_ms"] for r in sub), 1),
                "thinking_granted": sum(r["thinking_granted"] for r in sub),
            }
        times = [r["elapsed_ms"] for r in rows]
        summary[mode] = {
            "passed": sum(r["passed"] for r in rows),
            "total": len(rows),
            "median_ms": round(statistics.median(times), 1) if times else 0,
            "p90_ms": nearest_rank(times, 90),
            "max_ms": max(times) if times else 0,
            "greeting_reads": sum(
                r["reads"] for r in rows if r["kind"] == "greeting"
            ),
            "escalations_initial": sum(
                1 for r in rows if "initial" in r["thinking_stages"]
            ),
            "escalations_post_read": sum(
                1 for r in rows if "post_read" in r["thinking_stages"]
            ),
            "by_kind": by_kind,
        }
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--url", type=private_url, required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument(
        "--suites",
        nargs="+",
        choices=list(SUITES),
        default=list(SUITES),
    )
    parser.add_argument(
        "--modes",
        nargs="+",
        choices=["off", "always_high", "adaptive"],
        default=["off", "adaptive", "always_high"],
    )
    parser.add_argument(
        "--arms",
        nargs="+",
        help="Optional explicit mode:budget arms (e.g. off:256 adaptive:256 adaptive:384 adaptive:512 always_high:384)",
    )
    parser.add_argument("--budget", type=int, default=512)
    parser.add_argument("--repeats", type=int, default=1)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    # Pass binary path through sys.argv[1] expectation of smoke.py
    import sys

    sys.argv = [sys.argv[0], args.binary]

    if args.arms:
        arms = []
        for spec in args.arms:
            mode, raw_budget = spec.split(":", 1)
            budget = int(raw_budget)
            label = mode if mode == "off" else f"{mode}:{budget}"
            arms.append((mode, budget, label))
    else:
        arms = [(m, args.budget, m) for m in args.modes]
    arm_labels = [label for _, _, label in arms]

    all_rows = []
    for rep in range(args.repeats):
        # Rotate arm order across repeats for counterbalancing.
        order = arms[rep % len(arms) :] + arms[: rep % len(arms)]
        for suite_name in args.suites:
            for mode, budget, label in order:
                rows = run_mode(args.url, args.model, suite_name, mode, budget, arm_label=label)
                for r in rows:
                    r["repeat"] = rep + 1
                all_rows.extend(rows)
                args.out.write_text(
                    json.dumps(
                        {
                            "model": args.model,
                            "budget": args.budget,
                            "arms": arm_labels,
                            "summary": summarize(all_rows, arm_labels),
                            "rows": all_rows,
                        },
                        indent=2,
                    )
                    + "\n"
                )

    summary = summarize(all_rows, arm_labels)
    print("\n=== SUMMARY ===", flush=True)
    for mode, s in summary.items():
        print(
            f"{mode:15s}: {s['passed']}/{s['total']} passed | "
            f"median={s['median_ms']}ms p90={s['p90_ms']}ms max={s['max_ms']}ms | "
            f"greeting_reads={s['greeting_reads']} | "
            f"escalated initial={s['escalations_initial']} post_read={s['escalations_post_read']}",
            flush=True,
        )
        for kind, k in s["by_kind"].items():
            print(
                f"   - {kind:12s}: {k['passed']}/{k['total']} "
                f"median={k['median_ms']}ms think={k['thinking_granted']}",
                flush=True,
            )


if __name__ == "__main__":
    main()
