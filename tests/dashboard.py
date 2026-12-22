"""Optional Playwright exercise with disposable local data. No model is contacted."""

import json
import os
import secrets
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from picture_fixture import fixture_png
from playwright.sync_api import sync_playwright


def capture(page, name):
    if directory := os.environ.get("SCREENSHOTS"):
        page.screenshot(
            path=Path(directory) / f"{name}.png", full_page=True, animations="disabled"
        )
    assert page.evaluate("document.documentElement.scrollWidth <= window.innerWidth"), (
        name
    )


def exercise(browser, url, key, operations):
    page = browser.new_page(viewport={"width": 1366, "height": 900})
    page.set_default_timeout(4500)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.goto(url)
    capture(page, "signin")

    def enter(token):
        page.fill("#token", token)
        page.click("#enter")

    enter("invalid")
    page.wait_for_selector("#error")
    enter(operations)
    page.wait_for_selector("#overview")
    assert not page.is_visible("#historyNav") and not page.is_visible("#galleryNav")
    assert "Waiting for a voice reply" in page.inner_text("#performance")
    capture(page, "empty")
    page.click("#logout")
    enter(key)
    page.wait_for_selector("#recent a")
    assert not page.evaluate("localStorage.length+sessionStorage.length")
    assert not page.context.cookies()

    def metrics(route):
        response = route.fetch()
        data = response.json()
        data["events"] = [
            {
                "kind": "voice",
                "voice": "piper_joe",
                "at": data["now"] - i * 65,
                "duration_ms": n + 900,
                "client": "speaker",
                "first_audio_ms": n if i else 1200,
                "answer_audio_ms": n,
                "ack_ms": None if i else 1200,
                "transcription_ms": 200 + i * 12,
                "synthesis_ms": 751,
                "outcome": "ok" if i else "degraded",
            }
            for i, n in enumerate(
                [2333, 2350, 3105, 2211, 1425, 1802, 900, 2707, 2530, 1781]
            )
        ]
        route.fulfill(response=response, json=data)

    page.route("**/v1/dashboard", metrics)
    page.click("#refresh")
    page.wait_for_selector(".chart")
    assert "2.33 s" in page.inner_text("#performance")
    assert "Acknowledged at 1.20 s" in page.inner_text("#performance")
    capture(page, "overview")
    page.click("#galleryNav")
    page.wait_for_selector(".picture img")
    assert page.locator(".picture").count() == 4
    assert "Drawing" in page.inner_text("#pictures")
    capture(page, "gallery")
    page.click(".picture img")
    page.wait_for_selector("#viewer[open]")
    page.locator("#full").evaluate("img => img.decode()")
    assert page.locator("#full").evaluate("img => img.naturalWidth") == 512
    with page.expect_download() as saved:
        page.click("#download")
    assert saved.value.path().read_bytes() == fixture_png()
    page.keyboard.press("Escape")
    page.set_viewport_size({"width": 320, "height": 810})
    capture(page, "gallery320")
    page.click("nav a[href='#overview']")
    page.wait_for_selector("#overview")
    assert not page.locator("#pictures img").count()
    for width in [1024, 810, 390, 320]:
        page.set_viewport_size({"width": width, "height": 810})
        capture(page, f"overview{width}")
    page.set_viewport_size({"width": 390, "height": 810})
    page.locator("#recent a").first.click()
    page.wait_for_selector("#messages .bubble")
    assert "<script>" in page.inner_text("#messages")
    assert not page.locator("#messages script,#messages img,#messages a").count()
    capture(page, "thread")
    page.click("#back")
    page.fill("#search", "nonsense")
    assert "No matching" in page.inner_text("#threads")
    page.click("nav a[href='#agents']")
    page.select_option("#agentState", "attention")
    assert page.locator("#roster tbody tr").count() == 1
    capture(page, "agents")
    page.click("nav a[href='#activity']")
    page.check("#issues")
    assert page.locator("#log tbody tr").count() == 1
    capture(page, "activity")
    page.unroute("**/v1/dashboard")
    page.route("**/v1/dashboard", lambda route: route.abort())
    page.click("#refresh")
    page.wait_for_selector("#warning")
    assert page.inner_text("#sync") == "Offline"
    page.unroute("**/v1/dashboard")
    page.click("#refresh")
    page.wait_for_selector("#warning", state="hidden")
    page.click("#logout")
    assert not page.input_value("#token") and not page.inner_text("#messages")
    page.reload()
    assert page.is_visible("#token")
    assert not errors, errors
    page.close()


def test(folder):
    env = {k: v for k, v in os.environ.items() if not k.startswith("FAMILIAR_")}
    env["FAMILIAR_TOKEN_FILE"] = str(folder / "owner.token")
    (folder / "owner.token").write_text(secrets.token_hex(32))
    devices = []
    for identity, scope, grants in [
        ("speaker", "chat", []),
        ("desk", "dashboard", ["speaker"]),
        ("ops", "dashboard", []),
        ("feed", "publish", []),
    ]:
        devices.append(
            {
                "identity": {"id": identity, "scopes": [scope], "history_for": grants},
                "token": secrets.token_hex(32),
            }
        )
    devices[0]["identity"]["scopes"].append("images")
    devices[1]["identity"]["images_for"] = ["speaker"]
    registry = folder / "devices.json"
    registry.write_text(json.dumps(devices))
    db = folder / "history.db"
    provider = "http://127.0.0.1:1/v1"
    with subprocess.Popen(
        [
            sys.argv[1],
            "serve",
            "--llm",
            provider,
            "--stt",
            provider,
            "--tts",
            provider,
            "--devices-file",
            registry,
            "--database",
            db,
            "--listen",
            "127.0.0.1:0",
        ],
        env=env,
        stderr=subprocess.PIPE,
        text=True,
    ) as proc:
        try:
            line = proc.stderr.readline()
            assert "listening on" in line, line
            url = line.split()[-1]
            with sqlite3.connect(db) as conn:
                for i, question in enumerate(
                    [
                        "How do sundials work?",
                        "Which projects need my input?",
                        "Tell me about Saturn's rings",
                        "What's the weather this weekend?",
                    ]
                ):
                    conn.execute(
                        "INSERT INTO turns(owner,thread,id,prompt,answer,starts_thread,created) VALUES('speaker',?,?,?, ?,1,?)",
                        (
                            str(i),
                            str(i),
                            question,
                            "<script>throw 1</script> <img src=x>",
                            int(time.time()) - 500 + i * 100,
                        ),
                    )
                    conn.execute(
                        "INSERT INTO turn_sources VALUES (?,?)",
                        (
                            str(i),
                            json.dumps(
                                [{"title": "invalid", "url": "javascript:alert(1)"}]
                            ),
                        ),
                    )
                for i, state in enumerate(["failed", "queued", "rendering", "ready"]):
                    conn.execute(
                        "INSERT INTO image_jobs(turn_id,state,png) VALUES(?,?,?)",
                        (str(i), state, fixture_png() if state == "ready" else None),
                    )
            snapshot = {
                "hosts": ["desktop"],
                "offline": 0,
                "agents": [
                    {
                        "host": "desktop",
                        "project": project,
                        "task": task,
                        "state": state,
                        "needs_input": state == "blocked",
                    }
                    for project, task, state in [
                        ("Orchid", "Release candidate", "working"),
                        ("Field notes", "Map export", "idle"),
                        ("Workshop", "Build approval", "blocked"),
                    ]
                ],
            }
            req = urllib.request.Request(
                url + "/v1/agents",
                method="PUT",
                data=json.dumps(snapshot).encode(),
                headers={
                    "Content-Type": "application/json",
                    "Authorization": "Bearer " + devices[-1]["token"],
                },
            )
            with urllib.request.urlopen(req, timeout=3) as result:
                assert result.status == 204
            with sync_playwright() as p:
                browser = p.chromium.launch(executable_path=os.getenv("CHROME"))
                exercise(browser, url, devices[1]["token"], devices[2]["token"])
                browser.close()
        finally:
            proc.terminate()
            proc.wait(timeout=6)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        test(Path(temp))
    print(
        "PASS dashboard sign-in, client access, charts, history, filters, loss of connection, sign-out and narrow screens"
    )
