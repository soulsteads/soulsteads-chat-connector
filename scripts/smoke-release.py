#!/usr/bin/env python3
"""Exercise both installed developer fixtures with synthetic loopback data."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import select
import subprocess
import sys
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

root, version = Path(sys.argv[1]), sys.argv[2]
web = root / "soulsteads-chat-web-fixture"
approval = root / "soulsteads-chat-approval-fixture"


def short(binary, *args):
    return subprocess.run([binary, *args], capture_output=True, text=True, timeout=5)


@contextmanager
def local_process(binary, *args):
    env = dict(os.environ, WEB_CHAT_PORT="0", SOULSTEADS_WEB_UI="true")
    with subprocess.Popen([binary, *args], stderr=subprocess.PIPE, env=env) as process:
        try:
            readable, _, _ = select.select([process.stderr], [], [], 10)
            assert readable, "Fixture did not report a listening address"
            destination = re.search(rb"http://127\.0\.0\.1:([1-9][0-9]*)", process.stderr.readline())
            assert destination, "Fixture did not bind an ephemeral IPv4 loopback address"
            yield "http://127.0.0.1:" + destination[1].decode("ascii")
        finally:
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        assert process.poll() is not None


def send(origin, path, value=None, source=None):
    headers = {"Origin": source or origin, "Content-Type": "application/json"} if value is not None else {}
    payload = json.dumps(value).encode() if value is not None else None
    try:
        with urlopen(Request(origin + path, data=payload, headers=headers), timeout=5) as response:
            return response.status, response.read()
    except HTTPError as response:
        return response.code, response.read()


for binary in (web, approval):
    advertised = short(binary, "--version")
    assert advertised.returncode == 0 and advertised.stdout.strip() == f"{binary.name} {version}"
    help_message = short(binary, "--help")
    assert help_message.returncode == 0 and f"Usage: {binary.name}" in help_message.stdout
    assert b"http://" not in help_message.stderr.encode()
    assert short(binary, "--unknown").returncode != 0
    for args, setting in [(["--no-web-ui"], "true"), ([], "false")]:
        env = dict(os.environ, SOULSTEADS_WEB_UI=setting, WEB_CHAT_PORT="invalid")
        disabled = subprocess.run([binary, *args], env=env, capture_output=True, text=True, timeout=5)
        assert disabled.returncode == 0 and disabled.stderr.strip() == "Web UI disabled."

with local_process(web) as origin:
    assert send(origin, "/")[0] == 200
    assert send(origin, "/api/messages", {"text": "Synthetic message"}, "https://fixture.invalid")[0] == 403
    assert send(origin, "/api/messages", {"text": "Synthetic message"})[0] == 202
    for _ in range(70):
        _, response = send(origin, "/api/events?after=0")
        if b"The local demo received your message." in response:
            break
        time.sleep(0.1)
    else:
        raise AssertionError("The local fixture did not return its synthetic reply")

for flag, selection, expected in [
    ([], "approve", "Approval captured; nothing executed."),
    (["--thread"], "deny", "Denial captured; nothing executed."),
]:
    with local_process(approval, *flag) as origin:
        status, raw = send(origin, "/prompt")
        prompt = json.loads(raw)
        assert status == 200 and prompt["text"]
        choice = {"id": prompt["id"], "choice": selection}
        status, raw = send(origin, "/decision", choice)
        assert status == 200 and json.loads(raw)["result"] == expected
        assert send(origin, "/decision", choice)[0] == 409
print("Two installed local developer tools passed help/version, loopback WebChat and one-use approval/denial controls.")
