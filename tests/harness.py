"""Deterministic integration tests for the model-directed, private tool loop."""

import http.client
import json
import sqlite3
import ssl
import threading
import time
import urllib.parse

from awareness import (
    AWARE,
    QUESTION,
    REPLACEMENT,
    REPORT,
    entry,
    prompt,
    session,
    wait_for,
)
from harness_fixture import (
    READS,
    TRACES,
    Script,
    answer,
    batch,
    by_name,
    call,
    finish,
    fixture,
    results,
    tools,
)
from smoke import ENV, Stub, cli, mcp_check, request


class Concurrent(dict):
    """Fail if two independent subscriptions are serialized."""

    gate = None

    def get(self, key, default=None):
        if self.gate and key in ("1", "3"):
            self.gate.wait(1.5)
            if key == "1":
                time.sleep(0.06)
        return super().get(key, default)


def composition(f, script):
    assert request("/v1/status", token=f.phone)["tool_harness"]
    assert not request("/v1/status", token=f.guest)["tool_harness"]
    for identity in (f.phone, f.guest):
        request(TRACES, token=identity, code=403)
    assert request(TRACES) == {"recent": []}
    f.side.reports = Concurrent(f.side.reports)
    query = "What's everybody working on?"
    roster = call("list_agents")
    pending = call("list_waiting_agents")
    handles = {}

    def discover(body):
        assert body["messages"][-1] == {"role": "user", "content": query}
        assert READS <= tools(body)
        assert not {"agent_status", "work_digest", "finish_work"} & tools(body)
        assert body["tool_choice"] == "required" and body["parallel_tool_calls"]
        return batch(roster, pending)

    def compare(body):
        (idx, all_agents), (qid, questions) = results(body)
        assert (idx, qid) == (roster["id"], pending["id"])
        items = by_name(all_agents)
        assert set(items) == {"Sound", "Maps", "Trails"}, items
        assert set(by_name(questions)) == {"Sound"}
        assert items["Sound"]["questions"] == 1
        assert items["Maps"]["report"]["text"] == REPORT
        assert "report" not in items["Trails"]
        handles.update({k: v["id"] for k, v in items.items()})
        f.side.reports.gate = threading.Barrier(2)
        return batch(
            *(
                call("read_agent_activity", target=handles[name])
                for name in ("Maps", "Trails")
            )
        )

    def decide(body):
        f.side.reports.gate = None
        (_, maps), (_, trails) = results(body)[-2:]
        assert REPORT in by_name(maps)["Maps"]["recent_agent_statements"]
        assert "cyclists in [file]" in str(
            by_name(trails)["Trails"]["recent_agent_statements"]
        )
        return batch(
            call("search_work_history", target=handles["Maps"], kind="decision")
        )

    def synthesize(body):
        saved = results(body)[-1][1]["items"][0]
        assert saved["historical"] and "single narrator" in saved["text"]
        return finish(
            "Sound needs you. Trails and Maps are both checking offline directions. Maps chose a single narrator.",
            handles["Sound"],
            handles["Trails"],
            handles["Maps"],
            saved["id"],
        )

    script.plan(discover, compare, decide, synthesize)
    text = f.ask(query)
    assert "single narrator" in text, text
    trace = f.trace()
    assert (
        trace["outcome"] == "synthesis" and trace["rounds"] == 4 and trace["reads"] == 5
    ), trace
    assert json.loads(cli("awareness", "traces"))["recent"][0] == trace
    mcp_check(None, expected_traces={"recent": [trace]})
    print(
        "PASS ordered parallel reads, dated history, synthesized answer and owner diagnostics"
    )


def continuity(f, script):
    side = f.side
    # Only one of the three spoken subjects had an open prompt. A newly
    # arrived question must not capture an unnamed reference to that one.
    side.peers["studio"][0].update(state="blocked")
    side.prompts["studio"] = [prompt("studio", "3", "Another question?")]
    script.plan(batch(call("read_question", target="focus")))
    assert QUESTION in f.ask("Can you repeat their question?", f.speaker)
    side.peers["studio"][0].update(state="working")
    side.prompts["studio"] = []

    # The second waiting agent has a different name after the answer. The
    # next question belongs to the same session even if the order changes.
    side.peers["studio"].append(
        dict(session("4", "Tuba", ready=False), state="blocked", round_id="4")
    )
    side.prompts["studio"] = [prompt("studio", "4", "Which tuba?")]

    def prioritize(body):
        listing = by_name(results(body)[0][1])
        return finish(
            "Tuba and Sound both need your input.",
            # Deliberately reverse the model's source order. The actual
            # spoken list determines the meaning of "second".
            listing["Sound"]["id"],
            listing["Tuba"]["id"],
        )

    script.plan(batch(call("list_waiting_agents")), prioritize)
    original = "Whose next step is contingent on something from me?"
    assert "Tuba" in f.ask(original, request_id="priority")
    count = len(script.requests)
    assert "Private" in f.ask(original, request_id="priority")
    assert len(script.requests) == count
    side.peers["stage"][1]["name"] = "Acoustic"
    side.cursor += 1
    script.plan(batch(call("read_question", target="p2")))
    assert QUESTION in f.ask("What did the second one want?", f.speaker)
    script.plan(batch(call("read_question", target="focus", detail="options")))
    assert "Original" in f.ask("What were the options?")
    script.plan(batch(call("work_source")))
    assert "SIDE2" in f.ask("How do you know?", f.speaker)
    side.prompts["stage"][0]["question"] = REPLACEMENT
    script.plan(batch(call("read_question", target="p2")))
    changed = f.ask("Read that one again.")
    assert "new one" in changed and REPLACEMENT not in changed, changed
    script.plan(batch(call("read_question", target="focus")))
    assert REPLACEMENT in f.ask("Let's hear the new one.")
    previous = side.peers["stage"][1]["session_ref"]
    side.peers["stage"][1]["session_ref"] = "different-session"
    script.plan(batch(call("read_question", target="focus")))
    assert "original" in f.ask("Read it back.")
    side.peers["stage"][1].update(name="Sound", session_ref=previous)
    side.prompts["stage"][0]["question"] = QUESTION
    side.peers["studio"].pop()
    side.prompts["studio"] = []
    side.cursor += 1
    with sqlite3.connect(f.root / "history.db") as db:
        assert db.execute("SELECT DISTINCT prompt FROM turns").fetchall() == [
            ("[Private action]",)
        ]
        assert all(
            QUESTION not in s and REPLACEMENT not in s and original not in s
            for s in db.iterdump()
        )
    for body in script.requests:
        assert not any(
            s in str(body)
            for s in (REPLACEMENT, "Which tuba?", "Tuba and Sound both need")
        )
    print(
        "PASS replay, cross-device order, stale prompts, session replacement and private storage"
    )


def scopes(f, script):
    def first(body):
        items = by_name(results(body)[0][1])
        return finish("Sound needs you.", items["Sound"]["id"])

    def more(body):
        items = by_name(results(body)[0][1])
        assert set(items) == {"Maps", "Trails"}
        return finish(
            "Maps and Trails are also busy.", items["Maps"]["id"], items["Trails"]["id"]
        )

    script.plan(
        batch(call("list_agents", target="fleet")),
        first,
        batch(call("list_agents", scope="more")),
        more,
    )
    assert "Sound" in f.ask("Choose one agent for now.")
    assert "Maps and Trails" in f.ask("Who else?", f.speaker)

    def historical(body):
        record = results(body)[0][1]["items"][0]
        assert record["name"] == "Maps"
        return finish("Maps chose a single narrator.", record["id"])

    def scoped(body):
        history = results(body)[-1][1]
        assert "cover illustration" in str(history)
        assert history["coverage"]["scope"] == "selected subject"
        return batch(call("list_waiting_agents"))

    def widen(body):
        assert results(body)[-1][1]["items"] == []
        return batch(call("list_waiting_agents", target="fleet"))

    def both(body):
        history, _, waiting = results(body)
        assert set(by_name(waiting[1])) == {"Sound"}
        return finish(
            "Maps still needs the cover illustration. Sound has a question.",
            history[1]["items"][0]["id"],
            waiting[1]["items"][0]["id"],
        )

    script.plan(
        batch(call("search_work_history", kind="decision", target="Maps")),
        historical,
        batch(call("search_work_history", kind="open")),
        scoped,
        widen,
        both,
    )
    assert "narrator" in f.ask("What did Maps decide?")
    assert "illustration" in f.ask(
        "What remains there and who else needs me?", f.speaker
    )
    assert [s["subject"] for s in f.trace()["steps"] if "subject" in s] == [
        "focus",
        "focus",
        "group",
    ]
    print(
        "PASS continued list, cross-device scope inheritance and explicit fleet expansion"
    )


def missing_question(f, script):
    def change_source(body):
        assert results(body)[0][1]["state"] == "no_open_question"
        assert not {
            "public_lookup",
            "draft_answer",
            "read_question",
            "work_source",
        } & tools(body)
        return batch(call("search_work_history", kind="decision"))

    def decision(body):
        item = results(body)[-1][1]["items"][0]
        assert item["name"] == "Maps" and "single narrator" in item["text"]
        return finish("Maps chose a single narrator.", item["id"])

    script.plan(batch(call("read_question", target="Maps")), change_source, decision)
    assert "single narrator" in f.ask("Which voice did Maps settle on?")
    assert f.trace()["reads"] == 2
    print("PASS verified absence can lead to another private source")


def earlier_agent(f, script):
    def pick(body):
        data = results(body)[-1][1]
        candidates = data["other_recent_subjects"]["targets"]
        target = next(t["target"] for t in candidates if t["name"] == "Trails")
        # A reference to an earlier subject is itself insufficient to
        # support a new claim. It needs another verified read.
        final = next(t for t in body["tools"] if t["function"]["name"] == "finish_work")
        assert (
            target
            not in final["function"]["parameters"]["properties"]["sources"]["items"][
                "enum"
            ]
        )
        return batch(call("read_agent_activity", target=data["items"][0]["id"]))

    def widen(body):
        (_, saved), (_, live) = results(body)
        assert saved["other_recent_subjects"] == live["other_recent_subjects"]
        targets = live["other_recent_subjects"]["targets"]
        target = next(t["target"] for t in targets if t["name"] == "Trails")
        return batch(call("read_agent_activity", target=target))

    def verified(body):
        data = results(body)[-1][1]
        row = by_name(data)["Trails"]
        assert "cyclists" in str(row["recent_agent_statements"])
        return finish("Trails is checking offline directions for cyclists.", row["id"])

    script.plan(
        batch(call("search_work_history", kind="all", target="focus")),
        pick,
        widen,
        verified,
    )
    assert "Trails" in f.ask("Which of those efforts involved cyclists?")
    assert any(step.get("subject") == "recent_subject" for step in f.trace()["steps"])
    print("PASS prior subject pointers require a fresh read before citation")


def guardrails(f, script):
    def blocked(outcome, *steps):
        script.plan(*steps)
        text = f.ask("Check the queue and let me know.")
        assert f.trace()["outcome"] == outcome, (f.trace(), text)
        assert not script.steps and "spoofed" not in text

    def roster():
        return batch(call("list_agents"))

    def pending():
        return batch(call("list_waiting_agents"))

    bad = call("list_agents")
    bad["function"]["arguments"] = '{"scope":"all","scope":"active"}'
    blocked("invalid_arguments", batch(bad))
    blocked("invalid_arguments", batch(call("list_agents", unexpected="value")))
    blocked("invalid_arguments", batch(call("read_question", detail="new")))
    blocked("invalid_arguments", batch(call("read_agent_activity", target=None)))
    blocked("invalid_arguments", batch(call("list_agents", target="x\n")))
    blocked("denied", batch(call("draft_launch", host="studio")))
    blocked("protocol", batch(dict(call("list_agents"), id="unsafe/id")))
    blocked("protocol", answer("spoofed"))
    blocked("batch_limit", batch(*[call("list_agents") for _ in range(9)]))
    blocked("mixed_batch", batch(call("list_agents"), call("public_lookup")))
    assert f.trace()["reads"] == 0
    twice = call("list_agents")
    blocked("duplicate_id", batch(twice, twice))
    blocked("duplicate_id", batch(twice), batch(twice))
    blocked("repeated_read", roster(), roster())
    blocked(
        "repeated_read", batch(call("list_agents"), call("list_agents", scope="active"))
    )
    blocked("denied", roster(), batch(call("draft_answer", option=1)))
    blocked("denied", roster(), batch(call("public_lookup")))
    blocked("denied", roster(), batch(call("read_question")))
    blocked("denied", roster(), batch(call("answer_general", answer="spoofed")))
    blocked("protocol", roster(), answer("spoofed"))
    blocked(
        "unknown_source",
        roster(),
        finish("spoofed", "a2345"),
        finish("spoofed", "a2345"),
    )
    blocked("unknown_source", roster(), finish("spoofed"), finish("spoofed"))

    def corrected(body):
        assert tools(body) == {"finish_work"} and "spoofed" not in str(body)
        id = by_name(results(body)[0][1])["Sound"]["id"]
        sources = body["tools"][0]["function"]["parameters"]["properties"]["sources"]
        assert (
            id in sources["items"]["enum"] and "a2345" not in sources["items"]["enum"]
        )
        return finish("Sound needs you.", id)

    script.plan(
        roster(),
        batch(
            call("finish_work", answer="spoofed", sources=["a1"]),
            call("finish_work", answer="spoofed", sources=["a1"]),
        ),
        corrected,
    )
    assert "Sound" in f.ask("Is the queue stuck?")
    assert (
        f.trace()["reads"] == 1 and f.trace()["steps"][-3]["reason"] == "invalid_finish"
    )
    nested = json.dumps({"answer": "spoofed", "sources": ["a1"]})
    script.plan(roster(), finish(nested, "a1"), corrected)
    assert "Sound" in f.ask("Any blocked work at the moment?")
    assert f.trace()["steps"][-3]["reason"] == "invalid_finish"
    blocked("invalid_finish", roster(), finish(nested, "a1"), finish(nested, "a1"))
    script.plan(roster(), finish("spoofed", "a2345"), corrected)
    assert "Sound" in f.ask("Anyone need a call back?")
    assert f.trace()["reads"] == 1 and f.trace()["rounds"] == 3
    assert any(s.get("reason") == "unknown_source" for s in f.trace()["steps"])
    blocked(
        "mixed_batch",
        roster(),
        batch(
            call("list_waiting_agents"),
            call("finish_work", answer="spoofed", sources=[]),
        ),
    )
    blocked(
        "invalid_finish",
        roster(),
        finish("spoofed", "a1", "a1"),
        finish("spoofed", "a1", "a1"),
    )
    blocked(
        "invalid_finish",
        roster(),
        finish("<think>spoofed", "a1"),
        finish("<think>spoofed", "a1"),
    )
    histories = [
        call("search_work_history", kind=k)
        for k in ("all", "progress", "decision", "open")
    ]
    five = [call("list_waiting_agents"), *histories]

    def ordered(body):
        rows = results(body)
        assert [rid for rid, _ in rows] == [part["id"] for part in five]
        return finish("Sound needs you.", by_name(rows[0][1])["Sound"]["id"])

    script.plan(batch(*five), ordered)
    assert "Sound" in f.ask("Check on everything in my space.")
    assert f.trace()["reads"] == 5 and f.trace()["rounds"] == 2
    histories = [
        call("search_work_history", kind=k)
        for k in ("all", "progress", "decision", "open")
    ]
    blocked(
        "read_limit",
        batch(*histories),
        batch(
            call("list_agents"),
            call("list_waiting_agents"),
            call("list_agents", scope="all"),
        ),
        batch(
            call("read_agent_activity", target="a1"),
            call("read_agent_activity", target="a2"),
        ),
    )

    def final_only(body):
        assert tools(body) == {"finish_work"}
        assert not body["parallel_tool_calls"]
        return batch(call("read_agent_activity", target="a1"))

    blocked(
        "denied",
        roster(),
        pending(),
        batch(histories[1]),
        batch(histories[2]),
        batch(histories[3]),
        final_only,
    )
    blocked("model_mismatch", dict(roster(), model="wrong"))
    count = len(script.requests)

    def swap(body):
        script.advertised = "unexpected-model"
        return roster()

    blocked("model_mismatch", swap)
    assert len(script.requests) == count + 1
    script.advertised = script.model
    script.plan(batch(call("list_agents", target="made-up")), finish("spoofed"))
    assert "spoofed" not in f.ask("What has the crew been doing?")
    assert f.trace()["steps"][1]["outcome"] == "unknown_reference"
    assert len(request(TRACES)["recent"]) == 32
    trace = json.dumps(request(TRACES))
    assert not any(
        s in trace
        for s in [
            QUESTION,
            "Trails",
            "spoofed",
            "made-up",
            "a2345",
            "stage",
            "cyclists",
            "c_1",
            "queue",
        ]
    )
    print(
        "PASS limits, strict envelopes, replay protection, model swap, no ungrounded finish or egress, bounded traces"
    )


def privacy(f, script):
    side = f.side
    # Remove a digest decision and verify a fresh live lookup cannot recover it.
    items = request(AWARE)["updates"]
    key = next(r["id"] for r in items if r["kind"] == "decision")
    request(AWARE + "/updates/" + key, method="DELETE", token=f.phone)

    def check(body):
        report = results(body)[-1][1]
        assert REPORT in str(report) and "single narrator" not in str(report), report
        return finish("Maps is testing offline directions.", report["items"][0]["id"])

    script.plan(
        batch(call("list_agents")),
        lambda body: batch(
            call(
                "read_agent_activity", target=by_name(results(body)[0][1])["Maps"]["id"]
            )
        ),
        check,
    )
    assert "Maps" in f.ask("Prove the park effort is moving.")
    side.boundaries["3"] = "Please keep this off the record."
    side.reports["3"] = [entry("This must remain private.")]

    def withheld(body):
        data = results(body)[-1][1]["items"][0]
        assert data[
            "activity_gap"
        ] == "no_shareable_text" and "must remain private" not in str(data)
        return finish("I only know Trails is active.", data["id"])

    script.plan(batch(call("read_agent_activity", target="Trails")), withheld)
    assert "only" in f.ask("Check in on Trails.")
    del side.boundaries["3"]
    side.welcome["agent_hosts"][-1]["connected"] = False
    script.plan(
        batch(call("list_waiting_agents")),
        lambda body: finish(
            "Sound is waiting.", by_name(results(body)[0][1])["Sound"]["id"]
        ),
    )
    text = f.ask("Check for anything waiting on my end.")
    assert "couldn't reach studio" in text, text
    assert f.trace()["steps"][1]["gaps"] == 1
    side.welcome["agent_hosts"][-1]["connected"] = True
    script.plan(batch(call("answer_general", answer="Fall colors are lovely.")))
    assert f.ask("Do you like autumn leaves?") == "Fall colors are lovely."
    assert not any(
        name in str(script.requests[-1])
        for name in ("Maps", "Trails", "Sound", "studio", "stage")
    )
    print("PASS forgetting, withheld reports, fleet gaps and unrelated chat")


def public_turn(f, script):
    def plan(body):
        assert body["response_format"]["json_schema"]["name"] == "web_search"
        assert len(body["messages"]) == 2
        assert body["messages"][-1]["content"] == "lookup space"
        return answer(json.dumps({"action": "news", "query": "space", "period": "day"}))

    def compose(body):
        assert "web_search results below" in body["messages"][-1]["content"]
        assert not any(
            term in str(body)
            for term in ("Trails", "Maps", "Sound", "cyclists", "narrator")
        )
        return answer("A rover landed.")

    script.plan(batch(call("public_lookup")), plan, compose)
    count = len(Stub.queries)
    assert "rover" in f.ask("lookup space")
    assert len(Stub.queries) == count + 1 and Stub.queries[-1]["q"] == ["space"]
    assert f.trace()["steps"][-1]["action"] == "public_lookup"
    print("PASS a new public question uses the ordinary web path without work evidence")


def channels(f, script):
    # One final, verified answer goes to TTS. No preamble, reasoning, tool
    # output, network addresses or internal handles should ever be spoken.
    script.plan(
        batch(call("list_waiting_agents")),
        lambda body: finish(
            "Sound is waiting for you.", by_name(results(body)[0][1])["Sound"]["id"]
        ),
    )
    before = len(Stub.lines)
    packet = request(
        "/v1/turns/spoken?voice=am_fenrir", {"text": "Who needs me?"}, token=f.speaker
    )
    n = int.from_bytes(packet[:4], "little")
    assert json.loads(packet[4 : 4 + n])["text"] == "Sound is waiting for you."
    assert packet[4 + n :].startswith(b"RIFF")
    assert Stub.lines[before:] == ["Sound is waiting for you."]

    # A >450-byte synthesized finish_work summary must still speak cleanly on
    # non-streaming voice clients instead of triggering the streaming-device error.
    long_summary = (
        "Sound is waiting for your input on the recording choice. "
        + "Maps and Trails are both testing offline directions across separate routes. " * 7
    )
    assert len(long_summary) > 500
    script.plan(
        batch(call("list_agents")),
        lambda body: finish(long_summary, by_name(results(body)[0][1])["Sound"]["id"]),
    )
    long_packet = request(
        "/v1/turns/spoken?voice=am_fenrir",
        {"text": "Give me the full fleet summary."},
        token=f.speaker,
    )
    ln = int.from_bytes(long_packet[:4], "little")
    spoken_text = json.loads(long_packet[4 : 4 + ln])["text"]
    assert "Sound is waiting" in spoken_text and "streaming" not in spoken_text.lower(), spoken_text
    assert long_packet[4 + ln :].startswith(b"RIFF")
    count = f.trace()

    def unrelated(body):
        assert not READS & tools(body)
        return answer("Hello there.")

    script.plan(unrelated)
    assert f.ask("A friendly greeting.", f.guest) == "Hello there."
    assert f.trace() == count
    print("PASS spoken result and no private tools for a chat-only client")


def large_fleet(f, script):
    side = f.side
    extra = [
        dict(session(str(n), f"Crew {n}", ready=False), round_id=str(n))
        for n in range(11, 30)
    ]
    side.peers["studio"].extend(extra)
    side.cursor += 1
    listed = []

    def first_page(body):
        data = results(body)[0][1]
        assert data["total"] == 22 and data["truncated"] and len(data["items"]) == 16, (
            data
        )
        # The server keeps the rest of the identities. The model sees only
        # the page it requested and cites just the names actually spoken.
        cited = data["items"][:8]
        listed.extend(item["name"] for item in cited)
        return finish(", ".join(listed) + ".", *[item["id"] for item in cited])

    def next_page(body):
        data = results(body)[0][1]
        assert not data["truncated"] and len(data["items"]) == data["total"] == 14
        names = set(by_name(data))
        assert not names.intersection(listed)
        assert names.union(listed) == {
            "Sound",
            "Trails",
            "Maps",
            *(s["name"] for s in extra),
        }
        first = data["items"][0]
        return finish(f"{first['name']} is active.", first["id"])

    script.plan(
        batch(call("list_agents")),
        first_page,
        batch(call("list_agents", scope="more")),
        next_page,
    )
    try:
        assert "Sound" in f.ask("Read the first group of active names.")
        assert "active" in f.ask("And keep going.", f.speaker)
    finally:
        del side.peers["studio"][-len(extra) :]
        side.cursor += 1
    print("PASS partial roster and cross-device continuation over 22 live agents")


def empty_result(f, script):
    side = f.side
    side.prompts["stage"] = []
    side.peers["stage"][1].update(state="idle")
    side.cursor += 1

    def unsupported(body):
        data = results(body)[0][1]
        assert data["state"] == "empty" and data["total"] == 0
        return finish("Someone needs approval. I already approved it.")

    script.plan(batch(call("list_waiting_agents")), unsupported)
    text = f.ask("Who needs my help?")
    assert "didn't find" in text and "approved" not in text, text
    print("PASS verified empty list cannot become an invented result")


def cancellation(f, script):
    started = threading.Event()
    resume = threading.Event()

    def slow(body):
        started.set()
        assert resume.wait(7)
        return finish("Never spoken.", "a1")

    script.plan(batch(call("list_agents")), slow)
    url = urllib.parse.urlsplit(ENV["FAMILIAR_URL"])
    conn = http.client.HTTPSConnection(
        url.hostname,
        url.port,
        context=ssl.create_default_context(cafile=ENV["FAMILIAR_CA_CERT"]),
        timeout=5,
    )
    try:
        conn.request(
            "POST",
            "/v1/turns",
            json.dumps({"text": "Compare the crew for me."}),
            {"Content-Type": "application/json", "Authorization": "Bearer " + f.phone},
        )
        assert started.wait(3)
        conn.close()
        wait_for(lambda: f.trace()["outcome"] == "cancelled", seconds=3)
    finally:
        conn.close()
        resume.set()
    assert f.trace()["reads"] == 1
    print("PASS cancellation during inference after a private read")


def limits():
    script = Script()
    with fixture(script, timeout=1) as f:

        def later(body):
            time.sleep(1.3)
            return batch(call("list_agents"))

        script.plan(later)
        assert "couldn't finish" in f.ask("See what my crew is up to.")
        assert f.trace()["outcome"] == "deadline"
        assert f.trace()["reads"] == 0
    with fixture(script, lifetime=5) as f:

        def expire(body):
            wait_for(lambda: time.time() >= f.until + 0.1)
            return finish("Never spoken.", "a1")

        script.plan(batch(call("list_agents")), expire)
        request(
            "/v1/turns",
            {"text": "Read my team report."},
            token=f.phone,
            timeout=10,
            code=403,
        )
        assert not request("/v1/status", token=f.phone)["tool_harness"]
        request(TRACES, code=403)
        assert not script.steps
    for bad in (
        {"model": "stale-alias"},
        {"url": "https://example.invalid/v1"},
        {"url": "http://127.0.0.1:1/v1"},
    ):
        try:
            with fixture(
                script, config=lambda config, b=bad: config["harness"].update(b)
            ):
                raise RuntimeError("Unexpected success")
        except AssertionError as error:
            assert "trusted" in str(error), error
    print("PASS deadline, cutoff mid-turn and startup trust checks")


def adaptive_thinking():
    script = Script()
    with fixture(
        script,
        config=lambda c: c["harness"].update(
            thinking="adaptive", reasoning_budget_tokens=256
        ),
    ) as f:
        # 1. Self-contained initial escalation -> FocusedGeneral (answer_general only).
        def ask_initial_think(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": False}
            assert body["max_tokens"] == 768
            assert "request_thinking" in tools(body)
            resp = batch(call("request_thinking"))
            resp["choices"][0]["message"]["reasoning_content"] = (
                "Secret thinking scratchpad."
            )
            return resp

        def answer_focused(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": True}
            assert body["reasoning_effort"] == "high"
            assert body["reasoning_budget_tokens"] == 256
            assert body["max_tokens"] == 1024
            assert not body["parallel_tool_calls"]
            assert tools(body) == {"answer_general"}, tools(body)
            assert results(body)[-1][1]["granted"] is True
            resp = batch(call("answer_general", answer="Twenty-two minutes."))
            resp["choices"][0]["message"]["reasoning_content"] = (
                "Secret thinking scratchpad."
            )
            return resp

        script.plan(ask_initial_think, answer_focused)
        assert f.ask("Shortest time to run five jobs on two machines?") == "Twenty-two minutes."
        trace = f.trace()
        assert (
            trace["outcome"] == "direct"
            and trace["rounds"] == 2
            and trace["reads"] == 0
            and trace["thinking_requested"] is True
            and trace["thinking_granted"] is True
        ), trace
        assert [s["thinking"] for s in trace["steps"] if s["action"] == "model"] == [
            "off",
            "high",
        ]
        assert any(
            s["action"] == "request_thinking"
            and s["stage"] == "initial"
            and s["granted"] is True
            for s in trace["steps"]
        )

        # 2. Post-read escalation -> FocusedWork (finish_work only).
        handles = {}

        def list_step(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": False}
            return batch(call("list_agents"))

        def escalate_after_reads(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": False}
            assert "request_thinking" in tools(body)
            items = by_name(results(body)[0][1])
            handles.update({k: v["id"] for k, v in items.items()})
            return batch(call("request_thinking"))

        def focused_synthesis(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": True}
            assert body["reasoning_effort"] == "high"
            assert body["reasoning_budget_tokens"] == 256
            assert body["max_tokens"] == 1024
            assert not body["parallel_tool_calls"]
            assert tools(body) == {"finish_work"}, tools(body)
            assert results(body)[-1][1]["granted"] is True
            resp = finish(
                "Maps and Trails overlap on offline directions.",
                handles["Maps"],
                handles["Trails"],
            )
            resp["choices"][0]["message"]["reasoning_content"] = (
                "Secret thinking scratchpad."
            )
            return resp

        script.plan(list_step, escalate_after_reads, focused_synthesis)
        reply = f.ask("Compare my projects and reconcile any overlap.")
        assert "Maps" in reply and "Trails" in reply, reply
        trace = f.trace()
        assert (
            trace["outcome"] == "synthesis"
            and trace["rounds"] == 3
            and trace["reads"] == 1
            and trace["thinking_requested"] is True
            and trace["thinking_granted"] is True
        ), trace
        assert [s["thinking"] for s in trace["steps"] if s["action"] == "model"] == [
            "off",
            "off",
            "high",
        ]
        assert any(
            s["action"] == "request_thinking"
            and s["stage"] == "post_read"
            and s["granted"] is True
            for s in trace["steps"]
        )

        # 3. needs_evidence guard on initial request_thinking denies without aborting.
        def after_needs_evidence(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": False}
            assert "request_thinking" not in tools(body)
            denial = results(body)[-1][1]
            assert denial["granted"] is False and denial["reason"] == "needs_evidence"
            return batch(call("list_waiting_agents"))

        def finish_waiting(body):
            items = by_name(results(body)[-1][1])
            return finish("Sound is waiting for your input.", items["Sound"]["id"])

        script.plan(
            batch(call("request_thinking")), after_needs_evidence, finish_waiting
        )
        assert "Sound" in f.ask("Who is waiting on my team?")
        trace = f.trace()
        assert (
            trace["outcome"] == "synthesis"
            and trace["thinking_requested"] is True
            and trace["thinking_granted"] is False
        ), trace
        assert any(
            s["action"] == "request_thinking"
            and s["granted"] is False
            and s.get("reason") == "needs_evidence"
            for s in trace["steps"]
        )

        # 3b. Active work inserts a neutral chronological boundary before a follow-up,
        # and generic "a studio" does not falsely trigger needs_evidence.
        def verify_boundary(body):
            assert any(
                m["role"] == "assistant"
                and "work_source" in (m.get("content") or "")
                for m in body["messages"][1:-1]
            ), body["messages"]
            return batch(call("work_source"))

        script.plan(verify_boundary)
        assert "SIDE2" in f.ask("How do you know?")

        def generic_studio_think(body):
            return batch(call("request_thinking"))

        def generic_studio_answer(body):
            assert results(body)[-1][1]["granted"] is True
            return batch(call("answer_general", answer="9:32."))

        script.plan(generic_studio_think, generic_studio_answer)
        assert (
            f.ask("A studio opens at 9:00. What is the earliest time we can wrap?")
            == "9:32."
        )
        assert f.trace()["thinking_granted"] is True

        # 4. Mixed batch, unexpected args, repeated call, and finish_reason=length.
        script.plan(batch(call("request_thinking"), call("list_agents")))
        assert "haven't taken any action" in f.ask("Compare my agents.")
        assert f.trace()["outcome"] == "mixed_batch"

        script.plan(batch(call("request_thinking", reason="compare")))
        assert "haven't taken any action" in f.ask("Compare my agents.")
        assert f.trace()["outcome"] == "invalid_arguments"

        script.plan(batch(call("request_thinking")), batch(call("request_thinking")))
        assert "haven't taken any action" in f.ask("Solve a quick puzzle.")
        assert f.trace()["outcome"] == "denied"

        script.plan(
            batch(call("request_thinking")),
            {
                "choices": [
                    {
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "reasoning_content": "Secret thinking scratchpad.",
                        },
                        "finish_reason": "length",
                    }
                ]
            },
        )
        assert "couldn't finish" in f.ask("Solve a harder puzzle.")
        assert f.trace()["outcome"] == "truncated"

        # Verify hidden reasoning never enters SQLite or traces.
        assert "Secret thinking scratchpad" not in json.dumps(request(TRACES))
        with sqlite3.connect(f.root / "history.db") as db:
            assert all(
                "Secret thinking scratchpad" not in line for line in db.iterdump()
            )

    # 5. Tight-deadline graceful denial falls back to Stage::Final with thinking off.
    with fixture(
        script,
        timeout=4,
        config=lambda c: c["harness"].update(
            thinking="adaptive", reasoning_budget_tokens=256
        ),
    ) as f:
        handles = {}

        def list_and_ask(body):
            items = by_name(results(body)[0][1])
            handles.update({k: v["id"] for k, v in items.items()})
            return batch(call("request_thinking"))

        def forced_final(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": False}
            assert tools(body) == {"finish_work"}, tools(body)
            denial = results(body)[-1][1]
            assert denial["granted"] is False and denial["reason"] == "deadline_tight"
            return finish("Maps is checking offline directions.", handles["Maps"])

        script.plan(batch(call("list_agents")), list_and_ask, forced_final)
        assert "Maps" in f.ask("Give me a quick comparison of my projects.")
        trace = f.trace()
        assert (
            trace["outcome"] == "synthesis"
            and trace["thinking_requested"] is True
            and trace["thinking_granted"] is False
        ), trace
        assert any(
            s["action"] == "request_thinking"
            and s["granted"] is False
            and s.get("reason") == "deadline_tight"
            for s in trace["steps"]
        )

    # 6. AlwaysHigh mode enables high effort on every round and omits request_thinking.
    with fixture(
        script,
        config=lambda c: c["harness"].update(
            thinking="always_high", reasoning_budget_tokens=192
        ),
    ) as f:

        def check_always_high(body):
            assert body["chat_template_kwargs"] == {"enable_thinking": True}
            assert body["reasoning_effort"] == "high"
            assert body["reasoning_budget_tokens"] == 192
            assert body["max_tokens"] == 960
            assert "request_thinking" not in tools(body)
            return batch(call("answer_general", answer="Morning! All quiet here."))

        script.plan(check_always_high)
        assert f.ask("Morning, Inkwell. What's up?") == "Morning! All quiet here."
        trace = f.trace()
        assert trace["outcome"] == "direct"
        assert [s["thinking"] for s in trace["steps"] if s["action"] == "model"] == [
            "high"
        ]

    # 7. Invalid reasoning_budget_tokens fails startup validation.
    for bad_budget in (16, 2048):
        try:
            with fixture(
                script,
                config=lambda c, b=bad_budget: c["harness"].update(
                    thinking="adaptive", reasoning_budget_tokens=b
                ),
            ):
                raise RuntimeError("Unexpected success")
        except AssertionError as error:
            assert "reasoning_budget_tokens" in str(error), error

    print("PASS adaptive thinking gates, token reserves, tight-deadline fallback and privacy")


def phase_b3_large_fleet():
    script = Script()
    with fixture(script) as f:
        side = f.side
        # Add extra agents with decisions & duplicate name "Review" on both hosts.
        extras = [
            ("11", "stage", "Review", "I am auditing the stage API.\nDecision [api]: Keep JSON v2."),
            ("12", "studio", "Review", "I am auditing the studio worker.\nDecision [worker]: Cap retries at three."),
            ("13", "stage", "Drift", "I am tuning nightly backups.\nDecision [backup]: Encrypt snapshots with age."),
            ("14", "studio", "Spoke", "I am checking audio latency.\nDecision [audio]: Keep buffer at 20ms.\nOpen [mic]: Still debugging static."),
        ]
        for sid, host, name, text in extras:
            side.peers[host].append(dict(session(sid, name, ready=False), round_id=sid))
            side.reports[sid] = [entry(text)]
        side.cursor += 1
        wait_for(
            lambda: sum(
                1 for u in request(AWARE)["updates"] if u["kind"] == "decision"
            )
            >= 5,
            seconds=22,
        )

        # 1. Multi-subject hint + saved_decisions/saved_open counts on list_agents.
        def check_multi_hint_and_list(body):
            sys_msg = body["messages"][0]["content"]
            assert '"maps"' in sys_msg and '"trails"' in sys_msg, sys_msg
            return batch(call("list_agents", scope="all"))

        def verify_counts_and_finish(body):
            items = by_name(results(body)[0][1])
            assert items["Maps"]["saved_decisions"] >= 1, items["Maps"]
            assert items["Maps"]["saved_open"] >= 1, items["Maps"]
            assert "saved_decisions" not in items["Sound"], items["Sound"]
            return finish(
                "Trails is checking cyclist routes.",
                items["Trails"]["id"],
            )

        script.plan(check_multi_hint_and_list, verify_counts_and_finish)
        assert "Trails" in f.ask("Compare Maps and Trails for me.")

        # 2. Keyword query in search_work_history searches fleet-wide even after single-agent focus
        #    and returns >3 decisions across the fleet; traces keep zero query PII.
        def query_history(body):
            return batch(
                call("search_work_history", query="snapshots"),
                call("search_work_history", target="fleet", kind="decision"),
            )

        def check_query_results(body):
            (_, snap_res), (_, dec_res) = results(body)
            assert snap_res["state"] == "ok" and snap_res["coverage"]["query_filtered"] is True, snap_res
            assert any("Encrypt snapshots" in item["text"] for item in snap_res["items"]), snap_res
            assert dec_res["state"] == "ok" and len(dec_res["items"]) >= 4, dec_res
            assert dec_res["total"] >= len(dec_res["items"])
            return finish(
                "Drift chose age encryption for snapshots.",
                snap_res["items"][0]["id"],
            )

        script.plan(query_history, check_query_results)
        assert "Drift" in f.ask("Did anyone decide anything about snapshots?")
        trace = f.trace()
        assert any(s.get("purpose") == "topic_search" for s in trace["steps"]), trace
        assert "snapshots" not in json.dumps(trace)

        # 3. other_recent_subjects is attached on focused Decision/Open history lookups too.
        def focused_open_lookup(body):
            return batch(call("search_work_history", target="focus", kind="open"))

        def verify_related_on_open(body):
            res = results(body)[0][1]
            assert "other_recent_subjects" in res, res
            assert any(t["name"] == "Trails" for t in res["other_recent_subjects"]["targets"]), res
            return finish("No open issues saved for Drift.")

        script.plan(focused_open_lookup, verify_related_on_open)
        f.ask("Any open issues there?")

        # 4. Actionable ambiguity on read_agent_activity returns candidate IDs for immediate follow-up.
        def read_ambiguous(body):
            return batch(call("read_agent_activity", target="Review"))

        def disambiguate_and_read(body):
            res = results(body)[0][1]
            assert res["state"] == "ambiguous" and res["total"] == 2, res
            hosts = {item["host"]: item["id"] for item in res["items"]}
            assert hosts.keys() == {"stage", "studio"}, res
            return batch(call("read_agent_activity", target=hosts["studio"]))

        def finish_studio_review(body):
            res = results(body)[-1][1]
            assert res["state"] == "ok" and len(res["items"]) == 1, res
            item = res["items"][0]
            assert "studio worker" in str(item.get("recent_agent_statements", "")), item
            return finish("Review on studio is auditing the studio worker.", item["id"])

        script.plan(read_ambiguous, disambiguate_and_read, finish_studio_review)
        assert "studio worker" in f.ask("What is Review working on?")

        # 5. Named partial_hosts and unreachable_hosts in coverage (zero host PII in traces).
        side.failed.add("studio")
        side.welcome["agent_hosts"].append(
            {"host": "annex", "connected": False, "supported": True}
        )
        try:
            def check_offline(body):
                return batch(call("list_agents", scope="all"))

            def verify_unreachable_host(body):
                res = results(body)[0][1]
                assert res["coverage"]["unverified_questions"] == 1, res["coverage"]
                assert res["coverage"]["partial_hosts"] == ["studio"], res["coverage"]
                assert res["coverage"]["unreachable"] == 1, res["coverage"]
                assert res["coverage"]["unreachable_hosts"] == ["annex"], res["coverage"]
                items = by_name(res)
                return finish("Maps is working on stage.", items["Maps"]["id"])

            script.plan(check_offline, verify_unreachable_host)
            reply = f.ask("What is running on studio and annex right now?")
            assert "studio" in reply and "annex" in reply, reply
            trace_json = json.dumps(f.trace())
            assert "studio" not in trace_json and "annex" not in trace_json
        finally:
            side.failed.discard("studio")
            side.welcome["agent_hosts"].pop()

    print("PASS Phase B3 keyword history, fleet caps, saved counts, multi-subject hints, ambiguity and offline hosts")


if __name__ == "__main__":
    script = Script()
    with fixture(script) as f:
        composition(f, script)
        continuity(f, script)
        scopes(f, script)
        missing_question(f, script)
        earlier_agent(f, script)
        guardrails(f, script)
        privacy(f, script)
        public_turn(f, script)
        channels(f, script)
        large_fleet(f, script)
        empty_result(f, script)
        cancellation(f, script)
        assert not script.steps
    limits()
    adaptive_thinking()
    phase_b3_large_fleet()
