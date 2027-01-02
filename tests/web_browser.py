"""Account-free browser check for the browser provider API.

Build the web_provider_fixture example, then pass its executable path. Install Playwright
and its Chromium browser first, or set CHROMIUM_EXECUTABLE explicitly.
"""

import argparse
from base64 import b64decode
import os
from pathlib import Path
import re
import signal
import subprocess
from playwright.sync_api import expect, sync_playwright

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("example", type=Path)
binary = parser.parse_args().example.resolve(strict=True)
chrome = os.environ.get("CHROMIUM_EXECUTABLE")
env={**os.environ,"WEB_CHAT_PORT":"0","WEB_CHAT_FIXTURE_TOOLS":"1"}
with subprocess.Popen([binary], env=env, stderr=subprocess.PIPE, text=True, start_new_session=True) as proc:
    try:
        line=proc.stderr.readline()
        base=re.search(r"http://127\.0\.0\.1:\d+",line).group()
        with sync_playwright() as pw:
            browser=pw.chromium.launch(executable_path=chrome,args=["--no-sandbox"])
            for index,(width,height) in enumerate([(390,780),(1280,720)]):
                ctx=browser.new_context(viewport={"width":width,"height":height})
                p=ctx.new_page()
                errors=[]
                p.on("pageerror",lambda error: errors.append(str(error)))
                p.goto(base)
                expect(p.locator('article[data-role="assistant"]')).to_have_count(index * 4)
                previous=index * 4
                replies=p.locator('article[data-role="assistant"]')
                value=f"<b>plain {width}</b>"
                expect(p.locator("#typing")).to_be_hidden()
                p.locator("#message").fill(value)
                p.get_by_role("button", name="Send").click()
                p.locator("#typing").wait_for(state="visible")
                tool=replies.nth(previous)
                expect(tool).to_contain_text("Terminal — running")
                expect(tool).to_contain_text("cargo test --locked")
                expect(p.get_by_text("fixture input should stay hidden", exact=False)).to_have_count(0)
                tool_id=tool.get_attribute("data-id")
                assert tool_id
                expect(p.locator(f'article[data-id="{tool_id}"]')).to_contain_text("Terminal — completed")
                preview=replies.nth(previous+1)
                expect(preview.locator(".message-body")).to_have_text("Pong.")
                expect(preview.locator(".reply-quote")).to_have_text(value)
                expect(preview.locator(".reply-quote b")).to_have_count(0)
                expect(tool.locator(".reply-quote")).to_have_count(0)
                preview_id=preview.get_attribute("data-id")
                assert preview_id
                expect(p.locator(f'article[data-id="{preview_id}"]')).to_contain_text(
                    "The local demo received your message."
                )
                expect(p.locator("#typing")).to_be_hidden()
                expect(p.locator('article[data-role="assistant"]')).to_have_count(previous+2)
                assert p.locator('article[data-role="assistant"]').last.locator(".message-body b").inner_text()=="Pong."
                assert p.locator('article[data-role="user"]').last.locator(".message-body").inner_text()==value
                expect(p.get_by_text("fixture input should stay hidden", exact=False)).to_have_count(0)
                expect(p.get_by_text("fixture output should stay hidden", exact=False)).to_have_count(0)
                assert p.evaluate("document.documentElement.scrollWidth <= innerWidth")
                p.reload()
                p.get_by_text("The local demo received your message.",exact=False).nth(index).wait_for()
                expect(replies).to_have_count(previous+2)
                expect(replies.nth(previous+1).locator(".reply-quote")).to_have_text(value)
                expect(p.locator(f'article[data-id="{tool_id}"]')).to_contain_text("Terminal — completed")
                payload = bytes([0, 127, 128, 255]) + f"fixture {width}".encode()
                p.locator("#file").set_input_files({
                    "name": "too-big.bin", "mimeType": "application/octet-stream",
                    "buffer": bytes(2 * 1024 * 1024 + 1),
                })
                p.get_by_role("button", name="Send").click()
                expect(p.locator("#status")).to_have_text("Choose a file up to 2 MiB.")
                expect(replies).to_have_count(previous + 2)
                p.get_by_role("button", name="Remove file").click()
                expect(p.locator("#file")).to_have_value("")
                expect(p.locator("#status")).to_be_empty()
                p.locator("#file").set_input_files({
                    "name": "sample file.bin", "mimeType": "application/octet-stream",
                    "buffer": payload,
                })
                p.get_by_role("button", name="Send").click()
                expect(replies).to_have_count(previous + 3)
                expect(p.locator("#file")).to_have_value("")
                incoming = p.locator('article[data-role="user"]').last
                expect(incoming.get_by_role("link", name=f"sample file.bin ({len(payload)} bytes)")).to_be_visible()
                with p.expect_download() as file_return:
                    replies.last.get_by_role("link", name=f"sample file.bin ({len(payload)} bytes)").click()
                assert file_return.value.suggested_filename == "sample file.bin"
                assert file_return.value.path().read_bytes() == payload
                png = b64decode(
                    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4"
                    "nGP4n6DwHwAGYAJ/t9do/QAAAABJRU5ErkJggg=="
                )
                p.locator("#file").set_input_files({
                    "name": "fixture.png", "mimeType": "image/png", "buffer": png,
                })
                p.get_by_role("button", name="Send").click()
                expect(replies).to_have_count(previous + 4)
                image_link = replies.last.get_by_role("link", name=f"fixture.png ({len(png)} bytes)")
                with p.expect_download() as image_return:
                    image_link.click()
                assert image_return.value.suggested_filename == "fixture.png"
                assert image_return.value.path().read_bytes() == png
                p.reload()
                expect(replies).to_have_count(previous + 4)
                expect(image_link).to_be_visible()
                assert not errors
                print(f"{width}x{height}: typing, in-place tool status with hidden input/output, formatted single reply, literal inbound text, refresh, layout, and image and binary file upload/download passed",flush=True)
                ctx.close()
            # Use the same browser and the real provider, but keep scenario runs
            # separate from the earlier chat/attachment row-count assertions.
            cases = (
                ("happy", "Formatting", "Fixture complete."),
                ("parallel", "Parallel tools", "Fixture settled two independent tools."),
                ("tool_failed", "Failed tool", "Fixture tool failed."),
                ("long", "Long streaming reply", "Fixture Markdown"),
                ("rpc_error", "Agent RPC error", None),
                ("disconnect", "Agent disconnect", None),
            )
            for width, height in [(390, 780), (1280, 720)]:
                ctx = browser.new_context(viewport={"width": width, "height": height})
                p = ctx.new_page()
                errors = []
                p.on("pageerror", lambda error: errors.append(str(error)))
                p.goto(base)
                button = p.get_by_role("button", name="Run scenario")
                clear = p.get_by_role("button", name="Clear transcript")
                latest = p.get_by_role("button", name="Jump to latest")
                send = p.get_by_role("button", name="Send")
                transcript = p.locator("#transcript")
                status = p.locator("#scenario-status")
                evidence = p.get_by_role("list", name="Scenario evidence")
                clear.click()
                expect(p.locator("article")).to_have_count(0)
                for value, title, reply in cases:
                    p.get_by_label("Scenario", exact=True).select_option(value)
                    button.click()
                    expect(status).to_have_text(f"Passed · {title}", timeout=15000)
                    expect(evidence).to_contain_text("Passed: Typing appeared on the provider")
                    if reply:
                        expect(evidence).to_contain_text("Passed: Fixture completion and reply matched")
                        expect(p.get_by_text(reply, exact=value != "long").first).to_be_visible()
                    else:
                        expect(evidence).to_contain_text("Passed: The expected ACP fault ended")
                    expect(p.locator("#typing")).to_be_hidden(timeout=1800)
                    expect(send).to_be_in_viewport(ratio=1)
                    expect(status).to_be_in_viewport(ratio=1)
                    if value == "long":
                        p.wait_for_function("""() => {
                          const log = document.getElementById('transcript');
                          return log.scrollHeight > log.clientHeight &&
                            log.scrollHeight - log.scrollTop - log.clientHeight <= 1;
                        }""")
                        transcript.evaluate("log => log.scrollTop = 0")
                        expect(latest).to_be_visible()
                    if value == "rpc_error":
                        expect(latest).to_be_visible()
                        assert transcript.evaluate("log => log.scrollTop") == 0
                        latest.click()
                        expect(latest).to_be_hidden()
                    assert p.evaluate("document.documentElement.scrollWidth <= innerWidth")
                p.locator("#message").fill("Draft after clearing")
                clear.click()
                expect(p.locator("article")).to_have_count(0)
                expect(p.locator("#message")).to_have_value("Draft after clearing")
                send.click()
                p.get_by_label("Scenario", exact=True).select_option("rpc_error")
                button.click()
                expect(status).to_have_text("Passed · Agent RPC error", timeout=15000)
                expect(p.locator("#typing")).to_be_hidden(timeout=1800)
                expect(p.locator('article[data-role="user"]')).to_have_count(2)
                expect(send).to_be_in_viewport(ratio=1)
                if width == 1280:
                    # Miss an entire report in this tab while a second tab
                    # starts a newer run. Restore polling without reloading.
                    other = ctx.new_page()
                    other.goto(base)
                    p.route("**/api/scenario", lambda r: r.abort() if r.request.method == "GET" else r.continue_())
                    p.locator("#scenario").select_option("disconnect")
                    button.click()
                    expect(other.locator("#scenario-status")).to_have_text("Passed · Agent disconnect", timeout=10000)
                    other.locator("#scenario").select_option("happy")
                    other.get_by_role("button", name="Run scenario").click()
                    expect(other.locator("#scenario-status")).to_have_text("Passed · Formatting", timeout=15000)
                    p.unroute("**/api/scenario")
                    expect(status).to_have_text("Passed · Formatting")
                    expect(button).to_be_enabled()
                    other.close()
                assert not errors
                ctx.close()
                print(f"{width}x{height}: six ACP fixture scenarios passed through web provider", flush=True)
            browser.close()
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid,signal.SIGTERM)
