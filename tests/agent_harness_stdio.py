"""Exercise the offline test agent as a real spawned ACP stdio process."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import queue
import subprocess
import threading
import tempfile
import zlib


def check(binary, cwd=None):
    messages = queue.Queue()
    with subprocess.Popen(
        [binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        env={**os.environ, **({
            "SOULSTEADS_FIXTURE_CLIENT_WORKDIR": cwd,
            "SOULSTEADS_FIXTURE_REPLAY_CWD": cwd,
        } if cwd else {})},
    ) as child:
        def drain():
            for line in child.stdout:
                messages.put(line)
            messages.put(None)

        threading.Thread(target=drain, daemon=True).start()

        def recv():
            line = messages.get(timeout=5)
            assert line is not None, "fixture disconnected before completing the test"
            return json.loads(line)

        def send(method=None, id=None, **payload):
            packet = {"jsonrpc": "2.0", **payload}
            if method is not None:
                packet["method"] = method
            if id is not None:
                packet["id"] = id
            child.stdin.write(json.dumps(packet) + "\n")
            child.stdin.flush()

        def until(request_id):
            events = []
            for _ in range(24):
                packet = recv()
                if packet.get("id") == request_id and "method" not in packet:
                    return events, packet
                events.append(packet)
            raise AssertionError("request did not settle")

        def prompt(id, session, scenario, *parts):
            send("session/prompt", id, params={"sessionId": session, "prompt": [
                {"type": "text", "text": scenario}, *parts,
            ]})

        def update(packet):
            return packet["params"]["update"]

        try:
            send("initialize", 1, params={"protocolVersion": 1, "clientCapabilities": {
                "fs": {"readTextFile": True, "writeTextFile": True}, "terminal": True,
            }})
            assert recv()["result"]["protocolVersion"] == 1
            if cwd:
                send("session/load", 60, params={"sessionId":"fixture-recovery","cwd":cwd,"mcpServers":[]})
                events, restored = until(60)
                assert update(events[0])["content"]["text"] == "Recovered fixture transcript."
                assert restored["result"]["configOptions"][0]["currentValue"] == "high"
                send("session/load", 61, params={"sessionId":"fixture-recovery","cwd":"/wrong","mcpServers":[]})
                assert recv()["error"]["code"] == -32602
                send("session/new", 62, params={"cwd":cwd,"mcpServers":[]})
                sid = recv()["result"]["sessionId"]

                def reply_to_request(method, result):
                    message = recv()
                    assert message["method"] == method
                    assert message["params"]["sessionId"] == sid
                    send(id=message["id"], result=result)
                    return message["params"]

                prompt(63,sid,"fixture:fs")
                assert update(recv())["status"] == "in_progress"
                target = Path(cwd) / "soulsteads-fixture-output.txt"
                params = reply_to_request("fs/write_text_file",{})
                assert Path(params["path"]) == target
                assert Path(reply_to_request("fs/read_text_file",{"content":params["content"]})["path"]) == target
                events, end = until(63)
                assert update(events[0])["status"] == "completed"
                assert not target.exists(), "fixture must not touch the real filesystem"

                for req, scenario, action in [(64, "fixture:terminal", "output"), (65, "fixture:terminal-kill", "kill")]:
                    prompt(req,sid,scenario)
                    assert update(recv())["status"] == "in_progress"
                    params = reply_to_request("terminal/create",{"terminalId":"disposable-fixture"})
                    assert params["command"] == "printf" and params["cwd"] == cwd
                    assert params["outputByteLimit"] == 1024
                    assert reply_to_request("terminal/"+action, {"output":"synthetic","truncated":False} if action=="output" else {})["terminalId"] == "disposable-fixture"
                    assert reply_to_request("terminal/wait_for_exit",{"exitCode":0})["terminalId"] == "disposable-fixture"
                    assert reply_to_request("terminal/release",{})["terminalId"] == "disposable-fixture"
                    events, end = until(req)
                    assert update(events[0])["status"] == "completed"

                prompt(66, sid, "fixture:terminal")
                assert update(recv())["status"] == "in_progress"
                late = recv()
                assert late["method"] == "terminal/create"
                send("session/cancel", params={"sessionId":sid})
                assert recv()["result"]["stopReason"] == "cancelled"
                send(id=late["id"], result={"terminalId":"late-fixture"})
                assert reply_to_request("terminal/release",{})["terminalId"] == "late-fixture"
                prompt(67, sid, "fixture:parallel-tools")
                events, end = until(67)
                rows = [update(x) for x in events[:5]]
                assert [x["status"] for x in rows] == ["pending","in_progress","in_progress","failed","completed"]
                assert rows[0]["toolCallId"] == rows[2]["toolCallId"] == rows[4]["toolCallId"]
                assert rows[1]["toolCallId"] == rows[3]["toolCallId"] != rows[0]["toolCallId"]
                child.stdin.close()
                assert child.wait(timeout=5) == 0
                return

            for index, cwd in enumerate(["/fixture/one", "/fixture/two"], 2):
                send("session/new", index, params={"cwd": cwd, "mcpServers": []})
                assert recv()["result"]["sessionId"] == f"fixture-{index - 1}"
            send("session/list", 4, params={"cwd": "/fixture/one"})
            assert [x["sessionId"] for x in recv()["result"]["sessions"]] == ["fixture-1"]
            send("session/set_mode", 5, params={"sessionId":"fixture-1","modeId":"code"})
            assert recv()["result"] == {}
            send("session/set_config_option", 6, params={
                "sessionId":"fixture-1","configId":"effort","value":"high",
            })
            assert recv()["result"]["configOptions"][0]["currentValue"] == "high"

            prompt(7, "fixture-1", "fixture:happy")
            events, end = until(7)
            assert end["result"]["stopReason"] == "end_turn"
            updates = [update(x) for x in events]
            assert [x["sessionUpdate"] for x in updates] == [
                "available_commands_update", "plan", "agent_thought_chunk", "tool_call",
                "tool_call_update", "agent_message_chunk", "agent_message_chunk",
            ]
            assert updates[3]["toolCallId"] == updates[4]["toolCallId"]
            assert updates[4]["status"] == "completed"
            assert "".join(x["content"]["text"] for x in updates[-2:]) == "Fixture **complete**."

            send("session/load", 8, params={"sessionId":"fixture-1","cwd":"/fixture/one","mcpServers":[]})
            events, loaded = until(8)
            assert loaded["result"]["modes"]["currentModeId"] == "code"
            assert update(events[0])["content"]["text"] == "Fixture **complete**."
            assert loaded["result"]["configOptions"][0]["currentValue"] == "high"

            for id, option, expected in [(9, "fixture-allow", "completed"), (10, "fixture-deny", "failed")]:
                prompt(id, "fixture-1", "fixture:approval")
                start = update(recv())
                request = recv()
                assert request["method"] == "session/request_permission"
                send(id=request["id"], result={"outcome":{"outcome":"selected","optionId":option}})
                events, end = until(id)
                assert update(events[0])["status"] == expected
                assert update(events[0])["toolCallId"] == start["toolCallId"]
                assert "nothing executed" in update(events[1])["content"]["text"]
                assert end["result"]["stopReason"] == "end_turn"

            prompt(11, "fixture-1", "fixture:cancel")
            assert update(recv())["status"] == "in_progress"
            prompt(12, "fixture-2", "fixture:tool-failed")
            events, end = until(12)
            assert update(events[1])["status"] == "failed"
            send("session/cancel", params={"sessionId":"fixture-1"})
            assert recv()["result"]["stopReason"] == "cancelled"

            prompt(13, "fixture-1", "fixture:media",
                   {"type":"image","mimeType":"image/png","data":"AA=="},
                   {"type":"resource","resource":{"uri":"urn:fixture:input","text":"Input file"}})
            events, end = until(13)
            assert update(events[0])["content"]["text"] == "Fixture received 1 image block(s) and 1 embedded file(s)."
            assert base64.b64decode(update(events[1])["content"]["data"]).startswith(b"\x89PNG\r\n\x1a\n")
            assert update(events[2])["content"]["resource"]["text"].startswith("Offline fixture report.")

            known_png = base64.b64decode(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4"
                "nGP4n6DwHwAGYAJ/t9do/QAAAABJRU5ErkJggg=="
            )
            known_txt = b"Offline fixture input.\n"
            secret_label = "not-to-be-reflected.txt"

            def image_part(data):
                return {"type": "image", "mimeType": "image/png",
                        "data": base64.b64encode(data).decode()}

            def resource_part(data, blob=False):
                field = {"blob": base64.b64encode(data).decode()} if blob else {"text": data.decode()}
                return {"type": "resource", "resource": {
                    "uri": "urn:fixture:" + secret_label, "mimeType": "text/plain", **field,
                }}

            def verdict(id, scenario, *parts):
                prompt(id, "fixture-1", scenario, *parts)
                events, answer = until(id)
                assert answer["result"]["stopReason"] == "end_turn"
                assert len(events) == 1
                output = update(events[0])["content"]["text"]
                assert secret_label not in output and "Offline fixture input" not in output
                prefix, *fields = output.split()
                assert prefix == "fixture_media_verdict:v1"
                assert len(fields) == 6, output
                return dict(field.split("=", 1) for field in fields)

            def media_fields(kind, status, content):
                return {
                    kind: status,
                    kind + "_bytes": str(len(content) if content is not None else 0),
                    kind + "_sha256": hashlib.sha256(content).hexdigest() if content is not None else "none",
                }

            expected = {
                **media_fields("png", "exact", known_png),
                **media_fields("txt", "exact", known_txt),
            }
            assert verdict(81, "fixture:media-verdict", image_part(known_png),
                           resource_part(known_txt)) == expected
            assert verdict(82, "fixture:media-verdict", image_part(known_png),
                           resource_part(known_txt, blob=True)) == expected

            projection = (
                "fixture:media-verdict\n\n--- Mattermost text attachment: "
                + secret_label + " ---\n" + known_txt.decode()
                + "\n--- End Mattermost text attachment ---"
            )
            assert verdict(83, projection, image_part(known_png)) == expected
            no_file_lf = projection.replace("input.\n\n", "input.\n")
            assert verdict(84, no_file_lf) == {
                **media_fields("png", "missing", None),
                **media_fields("txt", "different", known_txt.rstrip(b"\n")),
            }
            assert verdict(85, "fixture:media-verdict",
                           {"type": "image", "mimeType": "image/png", "data": "not base64"}) == {
                **media_fields("png", "invalid", None),
                **media_fields("txt", "missing", None),
            }
            assert verdict(86, "fixture:media-verdict",
                           image_part(known_png), image_part(known_png),
                           resource_part(known_txt)) == {
                **media_fields("png", "invalid", None),
                **media_fields("txt", "exact", known_txt),
            }

            note = b"tEXtComment\x00fixture alternate representation"
            reencoded = (
                known_png[:-12] + (len(note) - 4).to_bytes(4, "big") + note
                + zlib.crc32(note).to_bytes(4, "big") + known_png[-12:]
            )
            assert verdict(87, "fixture:media-verdict", image_part(reencoded)) == {
                **media_fields("png", "different", reencoded),
                **media_fields("txt", "missing", None),
            }

            prompt(14, "fixture-1", "fixture:long")
            events, end = until(14)
            assert len(update(events[0])["content"]["text"]) > 4000
            prompt(17, "fixture-1", "fixture:fs")
            assert recv()["error"]["code"] == -32000  # capability alone is not permission
            prompt(15, "fixture-1", "fixture:rpc-error")
            assert recv()["error"]["code"] == -32000
            prompt(16, "fixture-1", "fixture:disconnect")
            assert update(recv())["status"] == "in_progress"
            assert messages.get(timeout=5) is None
            assert child.wait(timeout=5) == 0
        finally:
            if child.poll() is None:
                child.kill()
    print("Offline ACP harness passed session, streaming, tool, approval, cancellation, media, error, and disconnect checks.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    agent = parser.parse_args().agent.resolve(strict=True)
    check(agent)
    with tempfile.TemporaryDirectory(prefix="soulsteads-fixture-") as cwd:
        check(agent, cwd)
        check(agent, cwd)  # fresh process replays the same opt-in recovery fixture
    print("Client-tool negotiation, no real I/O, terminal cleanup and restart replay passed.")
