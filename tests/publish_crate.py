"""Run offline. Neither a real registry nor a real token is used here."""

from contextlib import contextmanager, redirect_stdout, redirect_stderr
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

ROOT = Path(__file__).resolve().parents[1]
P = runpy.run_path(str(ROOT / "scripts/publish-crate.py"))
SCOPE = P["main"].__globals__
VERSION = "0.4.0"
COMMIT = "a" * 40
HASH = "b" * 64
NAME = P["NAME"]


def fixture(extra=None):
    files = {
        ".cargo_vcs_info.json": json.dumps({"git": {"sha1": COMMIT}, "path_in_vcs": ""}).encode(),
        "Cargo.toml": (f'[package]\nname = "{NAME}"\nversion = "{VERSION}"\n'
                       'readme = "CRATE-README.md"\nlicense = "Apache-2.0"\n').encode(),
        "Cargo.toml.orig": b"original",
        "Cargo.lock": b"lock",
        "LICENSE": b"license",
        "NOTICE": b"notice",
        "THIRD-PARTY-NOTICES": b"third parties",
        "THIRD-PARTY-NOTICES.sha256": (P["sha"](b"third parties") + "  THIRD-PARTY-NOTICES\n").encode(),
        "CRATE-README.md": f'version = "{VERSION}"\n```rust\nfn main() {{}}\n```\nThe output is `example output`.\n'.encode(),
        "src/lib.rs": b'#![doc = include_str!("../CRATE-README.md")]\npub mod sdk {}',
        "examples/demo.rs": b"fn main() {}",
        "tests/unit/demo.rs": b"#[test] fn demo() {}",
    }
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz") as archive:
        for name, data in [*files.items(), *(extra or [])]:
            item = tarfile.TarInfo(f"{NAME}-{VERSION}/{name}")
            item.size = len(data)
            archive.addfile(item, io.BytesIO(data))
    return stream.getvalue()


class PublicationTests(unittest.TestCase):
    def test_archive_allows_only_documented_files_and_clean_source(self):
        P["inspect_package"](fixture(), VERSION, COMMIT)
        for name in ("Dockerfile", "scripts/publish.py", "src/keys.env", "tests/../local.rs",
                     "src/lib.rs", ".cargo/config.toml", "assets/image.png"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                P["inspect_package"](fixture([(name, b"unexpected")]), VERSION, COMMIT)
        with self.assertRaises(ValueError):
            P["inspect_package"](fixture(), VERSION, "c" * 40)

    def test_first_release_verification_is_bound_to_the_registry_source_and_digest(self):
        P["check_first"](P["FIRST"], P["FIRST_REVISION"], P["FIRST_SHA256"])
        for commit, digest in [(COMMIT, P["FIRST_SHA256"]), (P["FIRST_REVISION"], HASH)]:
            with self.assertRaises(ValueError):
                P["check_first"](P["FIRST"], commit, digest)
        P["check_first"](VERSION, COMMIT, HASH)

    def test_public_index_keeps_older_releases_but_rejects_yanks_duplicates_and_mismatches(self):
        row = {"name": NAME, "vers": VERSION, "cksum": HASH, "yanked": False}
        def lines(*rows):
            return b"\n".join(json.dumps(r).encode() for r in rows)
        P["check_index"](lines(dict(row, vers="0.3.0"), row), VERSION, HASH)
        for rows in [[], [row, row], [dict(row, yanked=True)], [dict(row, cksum="wrong")],
                     [dict(row, name="other")], [dict(row, vers="1.0.0")]]:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                P["check_index"](lines(*rows), VERSION, HASH)

    def test_availability_rejects_registry_errors_and_existing_uploads(self):
        first = json.dumps({"name": NAME, "vers": P["FIRST"]}).encode()
        new = json.dumps({"name": NAME, "vers": VERSION}).encode()
        def missing(url):
            if url == P["INDEX"]:
                return first
            self.assertEqual(url, f'{P["API"]}/{VERSION}')
            raise HTTPError(url, 404, "Not found", {}, io.BytesIO())
        with patch.dict(SCOPE, public=missing):
            P["available"](VERSION)
            with self.assertRaisesRegex(ValueError, "Already published"):
                P["available"](P["FIRST"])
        for bad in (b"", new, first.replace(NAME.encode(), b"other"), first):
            with patch.dict(SCOPE, public=lambda url: bad), self.assertRaises(ValueError):
                P["available"](VERSION)

        for code in (403, 404, 500):
            def unavailable(url):
                raise HTTPError(url, code, "Unavailable", {}, io.BytesIO())
            with patch.dict(SCOPE, public=unavailable), self.assertRaises(HTTPError):
                P["available"](VERSION)

        for code in (403, 500):
            def denied(url):
                if url == P["INDEX"]:
                    return first
                raise HTTPError(url, code, "Denied", {}, io.BytesIO())
            with patch.dict(SCOPE, public=denied), self.assertRaises(HTTPError):
                P["available"](VERSION)

    def test_clean_cargo_settings_ignore_inherited_registry_configuration(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, {
            "CARGO_REGISTRY_TOKEN": "fixture",
            "CARGO_REGISTRIES_CRATES_IO_TOKEN": "fixture",
            "CARGO_REGISTRIES_CRATES_IO_CREDENTIAL_PROVIDER": "fixture",
            "CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS": "fixture",
            "CARGO_SOURCE_CRATES_IO_REPLACE_WITH": "fixture",
            "CARGO_LOG": "trace",
            "CARGO_HTTP_DEBUG": "true",
        }):
            env = P["cargo_environment"](Path(tmp))
            self.assertEqual(env["CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS"], "cargo:token")
            self.assertFalse(any(key.startswith(("CARGO_REGISTRIES_", "CARGO_SOURCE_")) for key in env))
            self.assertNotIn("CARGO_REGISTRY_TOKEN", env)
            self.assertNotIn("CARGO_HTTP_DEBUG", env)
            self.assertNotIn("CARGO_LOG", env)
            source = Path(tmp) / "source"
            for directory in (Path(env["CARGO_HOME"]), source / ".cargo", Path(tmp) / ".cargo"):
                directory.mkdir(parents=True)
                for name in ("config", "config.toml"):
                    config = directory / name
                    config.touch()
                    with patch("sys.stdin.isatty", return_value=True), patch("getpass.getpass") as prompt, \
                         self.assertRaisesRegex(ValueError, "Cargo overrides"):
                        P["upload"](source, env)
                    prompt.assert_not_called()
                    config.unlink()

    def test_notices_cover_both_source_files(self):
        P["check_notices"](ROOT)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)
            for name in ("Cargo.toml", "Cargo.lock", "THIRD-PARTY-NOTICES"):
                (path / name).write_bytes((ROOT / name).read_bytes())
            for name in ("Cargo.toml", "Cargo.lock"):
                (path / name).write_text("changed")
                with self.assertRaisesRegex(ValueError, name):
                    P["check_notices"](path)
                (path / name).write_bytes((ROOT / name).read_bytes())

    def test_registry_consumer_requires_one_exact_lock_and_the_documented_output(self):
        guide = P["inspect_package"](fixture(), VERSION, COMMIT)
        exact = f'[[package]]\nname="{NAME}"\nversion="{VERSION}"\nsource="{P["SOURCE"]}"\nchecksum="{HASH}"\n'
        for lock, output, valid in [
            (exact, "example output", True),
            (exact.replace(VERSION, "9.9.9"), "example output", False),
            (exact.replace(HASH, "0" * 64), "example output", False),
            (exact.replace(P["SOURCE"], "git+fixture"), "example output", False),
            (exact.replace(NAME, "other"), "example output", False),
            (exact * 2, "example output", False),
            (exact, "wrong output", False),
        ]:
            with self.subTest(lock=lock, output=output), tempfile.TemporaryDirectory() as tmp:
                scratch = Path(tmp)
                def run(command, cwd, env, check, **kwargs):
                    self.assertNotIn("CARGO_REGISTRY_TOKEN", env)
                    self.assertIn(f'version = "={VERSION}", default-features = false', (cwd / "Cargo.toml").read_text())
                    self.assertEqual((cwd / "src/main.rs").read_text(), "fn main() {}\n")
                    self.assertEqual(Path(env["CARGO_HOME"]), scratch / "consumer-cargo")
                    if command == ["cargo", "generate-lockfile"]:
                        (cwd / "Cargo.lock").write_text(lock)
                    else:
                        self.assertEqual(command, ["cargo", "run", "--locked"])
                        return subprocess.CompletedProcess(command, 0, stdout=output)
                with patch("subprocess.run", side_effect=run) as runner:
                    def example():
                        P["run_example"](guide, VERSION, scratch, P["cargo_environment"](scratch), digest=HASH)
                    if valid:
                        example()
                    else:
                        with self.assertRaises(ValueError):
                            example()
                    self.assertEqual(runner.call_count, 2 if lock == exact else 1)

    def exercise(self, mode):
        @contextmanager
        def source(commit, path, env):
            self.assertEqual(commit, COMMIT)
            path.mkdir()
            (path / "Cargo.toml").write_text(f'[package]\nname = "{NAME}"\nversion = "{VERSION}"\n')
            (path / "Cargo.lock").write_text("lock")
            (path / "THIRD-PARTY-NOTICES").write_text("".join(
                f"{name} SHA-256: {P['sha']((path / name).read_bytes())}\n" for name in ("Cargo.toml", "Cargo.lock")))
            yield path

        payload = fixture()
        calls = []

        def run(command, cwd, env, check, **kwargs):
            self.assertNotIn("CARGO_REGISTRY_TOKEN", env)
            self.assertNotIn("CARGO_REGISTRIES_CRATES_IO_TOKEN", env)
            calls.append(tuple(command))
            package = Path(env["CARGO_TARGET_DIR"]) / "package" / f"{NAME}-{VERSION}.crate"
            if command[:2] == ("cargo", "package"):
                package.with_suffix("").mkdir(parents=True)
                (package.with_suffix("") / "Cargo.lock").write_text("lock")
                package.write_bytes(payload)
            if command[:2] == ("cargo", "publish"):
                self.assertIn("--dry-run", command)
                if mode == "tamper":
                    package.write_bytes(b"changed")
            if command == ["cargo", "run", "--offline"]:
                self.assertIn(str(package.with_suffix("")), (cwd / "Cargo.toml").read_text())
                return subprocess.CompletedProcess(command, 0, stdout="wrong" if mode == "guide" else "example output")

        argv = ["publish-crate.py"]
        if mode != "default":
            argv.extend(["--revision", COMMIT, "--publish", VERSION, "--sha256",
                         HASH if mode == "wrong-digest" else P["sha"](payload)])
        def git(command, **kwargs):
            return COMMIT if command[1] == "rev-parse" else b""
        with patch("sys.argv", argv), patch.dict(os.environ, CARGO_REGISTRY_TOKEN="fixture",
             CARGO_REGISTRIES_CRATES_IO_TOKEN="fixture"), patch("sys.stdin.isatty", return_value=True), \
             patch.dict(SCOPE, checkout=source, available=lambda _: None), \
             patch.dict(SCOPE, upload=unittest.mock.Mock(), verify=unittest.mock.Mock()), \
             patch("getpass.getpass") as prompt, patch("subprocess.run", side_effect=run), \
             patch("subprocess.check_output", side_effect=git), redirect_stdout(io.StringIO()):
            errors = {"tamper": "changed the archive", "guide": "example output", "wrong-digest": "checksum differs"}
            if mode in errors:
                with self.assertRaisesRegex(ValueError, errors[mode]):
                    P["main"]()
            else:
                P["main"]()
            prompt.assert_not_called()
            self.assertEqual(SCOPE["upload"].call_count, int(mode == "success"))
            self.assertEqual(SCOPE["verify"].call_count, int(mode == "success"))
            if mode == "success":
                self.assertEqual(SCOPE["verify"].call_args.args[:3], (VERSION, P["sha"](payload), COMMIT))
        self.assertEqual(sum(cmd[:2] == ("cargo", "publish") for cmd in calls), int(mode not in ("wrong-digest", "guide")))
        if mode not in ("wrong-digest", "guide"):
            self.assertIn("--dry-run", calls[-1])
            self.assertIn(("cargo", "run", "--offline"), calls)

    def test_default_clean_head_never_prompts_or_uploads(self):
        self.exercise("default")

    def test_bad_guide_or_wrong_or_changed_digest_stops_before_the_prompt(self):
        for mode in ("guide", "wrong-digest", "tamper"):
            with self.subTest(mode=mode):
                self.exercise(mode)

    def test_future_release_qualifies_then_uploads_and_verifies_once(self):
        self.exercise("success")

    def test_upload_requires_explicit_checksum_version_revision_and_terminal(self):
        args = ["--publish", VERSION, "--sha256", HASH, "--revision", COMMIT]
        for command, tty in [(args[:2], True), (args[:4], True), (args, False),
                             (args + ["--verify", VERSION], True), (["--publish"], True)]:
            with patch("sys.argv", ["publish-crate.py", *command]), patch("sys.stdin.isatty", return_value=tty), \
                 patch("subprocess.run") as run, redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                P["main"]()
            run.assert_not_called()

    def test_single_upload_suppresses_credentials_and_never_retries_errors(self):
        secret = "synthetic-placeholder"
        result = subprocess.CompletedProcess([], 1, stdout=secret.encode())
        with patch("sys.stdin.isatty", return_value=True), patch("getpass.getpass", return_value=secret), \
             patch("subprocess.run", return_value=result) as run, redirect_stdout(io.StringIO()) as output:
            with self.assertRaises(ValueError):
                P["upload"](ROOT, P["cargo_environment"](ROOT))
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0], ["cargo", "publish", "--locked", "--all-features",
                                                "--no-verify", "--registry", "crates-io"])
        self.assertNotIn(secret, output.getvalue())


if __name__ == "__main__":
    unittest.main(verbosity=2)
