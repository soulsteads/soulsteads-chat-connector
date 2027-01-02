"""Exercise the local WebChat approval fixture with genuine browser clicks."""
import os
from pathlib import Path
import subprocess
import sys
from playwright.sync_api import expect, sync_playwright

binary = Path(sys.argv[1]).resolve(strict=True)
chrome = os.getenv("CHROMIUM_EXECUTABLE")
with sync_playwright() as playwright:
    browser = playwright.chromium.launch(executable_path=chrome, args=["--no-sandbox"])
    for threaded, width, height in ((False, 390, 780), (True, 1280, 720)):
        args = [binary] + (["--thread"] if threaded else [])
        with subprocess.Popen(args, stderr=subprocess.PIPE, text=True) as proc:
            try:
                url = proc.stderr.readline().strip()
                assert url.startswith("http://127.0.0.1:"), url
                context = browser.new_context(viewport={"width": width, "height": height})
                page = context.new_page()
                errors = []
                page.on("pageerror", lambda error: errors.append(str(error)))
                page.route("**/prompt", lambda route: route.abort(), times=1)
                page.goto(url)
                status = page.get_by_role("status")
                check = page.get_by_role("button", name="Check status")
                expect(status).to_contain_text("Could not load")
                check.click()
                expect(page.get_by_text("Approve this fixture action?")).to_be_visible()
                first, replay = ("Deny", "Approve") if threaded else ("Approve", "Deny")
                submit = page.get_by_role("button", name=first)
                other = page.get_by_role("button", name=replay)
                # The first request never reaches the server. A read-only check
                # may offer the prompt again without submitting a decision.
                page.route("**/decision", lambda route: route.abort(), times=1)
                submit.click()
                expect(status).to_contain_text("Decision unconfirmed")
                expect(other).to_be_disabled()
                check.click()
                expect(submit).to_be_enabled()
                stale = context.new_page()
                stale.goto(url)
                stale_choice = stale.get_by_role("button", name=replay)
                expect(stale_choice).to_be_enabled()
                posts = []
                page.on("request", lambda r: posts.append(r.url) if r.method == "POST" else None)
                if threaded:
                    # Commit a real decision but lose the response on the way back.
                    def lose_response(route):
                        assert route.fetch().status == 200
                        route.abort()

                    page.route("**/decision", lose_response, times=1)
                submit.dblclick()
                if threaded:
                    expect(status).to_contain_text("Decision unconfirmed")
                    check.click()
                recorded = ("Denial" if threaded else "Approval") + " captured; nothing executed."
                expect(status).to_have_text(recorded)
                expect(submit).to_be_disabled()
                expect(other).to_be_disabled()
                assert posts == [url + "/decision"]
                with stale.expect_response("**/decision") as response:
                    stale_choice.click()
                assert response.value.status == 409
                expect(stale.get_by_role("status")).to_have_text("Already decided. " + recorded)
                page.reload()
                expect(status).to_have_text(recorded)
                expect(submit).to_be_disabled()
                assert not errors
                context.close()
                print(f"{'thread' if threaded else 'main'} ({width}x{height}): click accepted, replay rejected")
            finally:
                proc.terminate()
