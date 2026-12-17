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
                page = browser.new_page(viewport={"width": width, "height": height})
                page.goto(url)
                expect(page.get_by_text("Approve this fixture action?")).to_be_visible()
                first, replay = ("Deny", "Approve") if threaded else ("Approve", "Deny")
                page.get_by_role("button", name=first).click()
                expect(page.get_by_role("status")).to_have_text(
                    ("Denial" if threaded else "Approval") + " captured; nothing executed."
                )
                page.get_by_role("button", name=replay).click()
                expect(page.get_by_role("status")).to_have_text("Approval unavailable.")
                page.close()
                print(f"{'thread' if threaded else 'main'} ({width}x{height}): click accepted, replay rejected")
            finally:
                proc.terminate()
