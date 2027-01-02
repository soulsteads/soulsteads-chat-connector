#!/usr/bin/env python3
"""Offline fixtures only; never contact GitHub, a registry, or a chat provider."""
from hashlib import sha256
import json
from pathlib import Path
import runpy
import tempfile
import tomllib
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
P = runpy.run_path(str(ROOT / "scripts/registry-publish-policy.py"))
SHA = "a" * 40
DIGEST = "b" * 64


class PolicyTests(unittest.TestCase):
    def test_moved_tag_and_changed_public_crate_are_refused(self):
        ref = {"object": {"type": "tag", "sha": P["RELEASE_TAG_OBJECT"]}}
        assets = [{"name": P["CRATE"], "digest": "sha256:" + P["RELEASE_CRATE_SHA256"]}]
        check = P["check_published_source"]
        with patch.dict(P["RELEASE"], {"verify_published": unittest.mock.Mock()}) as release:
            with patch("subprocess.check_output", side_effect=[json.dumps(ref), json.dumps(assets)]):
                check()
            release["verify_published"].assert_called_once_with(
                "v0.3.0", P["REPO"], P["RELEASE_ID"], P["RELEASE_SHA"])
            for changed in [dict(ref["object"], type="commit"), dict(ref["object"], sha=SHA)]:
                with self.subTest(changed=changed), patch("subprocess.check_output",
                        return_value=json.dumps({"object": changed})), self.assertRaises(ValueError):
                    check()
            for changed in [[], assets * 2, [dict(assets[0], digest="sha256:" + DIGEST)]]:
                with self.subTest(assets=changed), patch("subprocess.check_output",
                        side_effect=[json.dumps(ref), json.dumps(changed)]), self.assertRaises(ValueError):
                    check()

    def test_prepare_source_uses_only_the_pinned_annotated_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp).resolve() / "sdk"
            for oid, sha in [(SHA, P["RELEASE_SHA"]), (P["RELEASE_TAG_OBJECT"], SHA)]:
                with patch("subprocess.check_output", return_value=f"{oid}\n{sha}\n"), \
                        patch("subprocess.run") as run, self.assertRaises(ValueError):
                    P["prepare_source"](directory)
                run.assert_not_called()
            with patch("subprocess.check_output",
                       return_value=f'{P["RELEASE_TAG_OBJECT"]}\n{P["RELEASE_SHA"]}\n'), \
                    patch("subprocess.run") as run:
                P["prepare_source"](directory)
                self.assertEqual(run.call_args_list[0].args[0],
                                 ["git", "merge-base", "--is-ancestor", P["RELEASE_SHA"], "HEAD"])
                self.assertEqual(run.call_args.args[0],
                                 ["git", "worktree", "add", "--detach", str(directory), P["RELEASE_SHA"]])
            directory.mkdir()
            with self.assertRaises(ValueError):
                P["prepare_source"](directory)
            with self.assertRaises(ValueError):
                P["prepare_source"](Path.cwd() / "nested-release")

    def test_current_source_matches_notices_and_guide(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        current_version = manifest["package"]["version"]
        self.assertIn(f'version = "{current_version}"', (ROOT / manifest["package"]["readme"]).read_text())
        self.assertEqual([row["version"] for row in lock["package"]
                          if row["name"] == P["PRODUCT"]], [current_version])
        notices = (ROOT / "THIRD-PARTY-NOTICES").read_bytes()
        self.assertEqual((ROOT / "THIRD-PARTY-NOTICES.sha256").read_text().split(),
                         [sha256(notices).hexdigest(), "THIRD-PARTY-NOTICES"])
        for name in ["Cargo.toml", "Cargo.lock"]:
            digest = sha256((ROOT / name).read_bytes()).hexdigest()
            self.assertIn(f"{name} SHA-256: {digest}", notices.decode().splitlines())


    def test_historical_package_has_its_own_digest(self):
        with tempfile.TemporaryDirectory() as temporary:
            crate = Path(temporary) / P["CRATE"]
            crate.write_bytes(b"historical")
            digest = sha256(crate.read_bytes()).hexdigest()
            P["verify_local_crate"](crate, digest)
            crate.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                P["verify_local_crate"](crate, digest)
            with self.assertRaises(ValueError):
                P["verify_local_crate"](crate, "")

    def test_release_guide_matches_the_generated_asset_names(self):
        guide = (ROOT / "docs/RELEASES.md").read_text()
        version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
        for name in P["RELEASE"]["expected_names"]("v" + version):
            self.assertIn(name, guide)

    def test_empty_cache_rehearsal_fetches_before_offline_tests(self):
        rehearsal = (ROOT / "scripts/qualify-release-source.sh").read_text()
        ci = (ROOT / ".github/workflows/ci.yml").read_text()
        self.assertIn("bash scripts/qualify-release-source.sh", ci)
        self.assertIn('export CARGO_HOME="$scratch/cargo"', rehearsal)
        commands = ["prepare-source", "cargo fetch --locked", "cargo package --locked",
                    'check-package "$crate"', "bash scripts/check-default-sdk.sh",
                    "bash scripts/check-consumer.sh",
                    'check-package "$crate"']
        for command in commands:
            self.assertIn(command, rehearsal)
            rehearsal = rehearsal.split(command, 1)[1]


if __name__ == "__main__":
    unittest.main(verbosity=2)
