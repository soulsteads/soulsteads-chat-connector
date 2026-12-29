#!/usr/bin/env python3
"""Prepare, explicitly publish, or independently verify one Chat Connector release."""

import argparse
from contextlib import contextmanager
import getpass
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import warnings
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

ROOT = Path(__file__).resolve().parents[1]
NAME = "soulsteads-chat-connector"
INDEX = f"https://index.crates.io/so/ul/{NAME}"
API = f"https://crates.io/api/v1/crates/{NAME}"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"
ROOT_FILES = {
    ".cargo_vcs_info.json", "Cargo.toml", "Cargo.toml.orig", "Cargo.lock", "CRATE-README.md",
    "LICENSE", "NOTICE", "THIRD-PARTY-NOTICES", "THIRD-PARTY-NOTICES.sha256",
}
MAX_SIZE = 10 * 1024 * 1024
# This source intentionally excludes the GitHub release tooling and its fixtures.
# Keep the digest outside the packaged revision. Cargo embeds that revision.
FIRST = "0.3.0"
FIRST_REVISION = "84d59fc1229aa31fcc116367164013c77d38f496"
FIRST_SHA256 = "ed80a308cec66c42b4af82fd7f8c5d9e9b4515771bde5577b4eaf147b1fe70e0"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def cargo_environment(scratch):
    # Inherited registry settings can redirect the upload or select a different
    # credential helper. Keep compiler options and use a private Cargo home.
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("CARGO_REGISTRY_", "CARGO_REGISTRIES_", "CARGO_SOURCE_"))
           and key not in {"CARGO_LOG", "CARGO_HTTP_DEBUG"}}
    return {**env, "CARGO_HOME": str(scratch / "cargo"), "CARGO_TARGET_DIR": str(scratch / "target"),
            "CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS": "cargo:token"}


def check_config(source, env):
    # Cargo also searches the working directory and all of its ancestors.
    config_dirs = [Path(env["CARGO_HOME"]), *(p / ".cargo" for p in (source, *source.parents))]
    for directory in config_dirs:
        for filename in ("config.toml", "config"):
            require(not (directory / filename).exists(), "Use a clean temporary directory without Cargo overrides.")


def check_notices(source):
    notices = (source / "THIRD-PARTY-NOTICES").read_bytes()
    for name in ("Cargo.toml", "Cargo.lock"):
        digest = sha((source / name).read_bytes())
        require(f"{name} SHA-256: {digest}".encode() in notices.splitlines(),
                f"Refresh the third-party notices for {name}.")


def inspect_package(archive, version, revision):
    """Check the actual payload, including Cargo's generated manifest and Git provenance."""
    require(0 < len(archive) <= MAX_SIZE, "Invalid compressed package size.")
    prefix = f"{NAME}-{version}/"
    files = {}
    total = 0
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as package:
        for item in package:
            path = item.name.removeprefix(prefix)
            total += item.size
            require(item.isfile() and path != item.name and path not in files and total <= MAX_SIZE
                    and (path in ROOT_FILES or re.fullmatch(r"(src|examples|tests)/([\w-]+/)*[\w-]+\.rs", path)),
                    f"Unexpected archive entry: {item.name}")
            files[path] = package.extractfile(item).read()
    require(ROOT_FILES.union({"src/lib.rs"}) <= files.keys(), "Incomplete package.")
    vcs = json.loads(files[".cargo_vcs_info.json"])
    require(vcs == {"git": {"sha1": revision}, "path_in_vcs": ""}, "Expected the clean reviewed commit.")
    manifest = tomllib.loads(files["Cargo.toml"].decode())
    metadata = manifest["package"]
    require(metadata["name"] == NAME and metadata["version"] == version
            and metadata["readme"] == "CRATE-README.md" and metadata["license"] == "Apache-2.0",
            "Unexpected package identity, README or license.")
    require(all(target["path"] in files for group in ("example", "test") for target in manifest.get(group, [])),
            "Missing Cargo target.")
    require(files["THIRD-PARTY-NOTICES.sha256"].decode() ==
            sha(files["THIRD-PARTY-NOTICES"]) + "  THIRD-PARTY-NOTICES\n", "Notice digest changed.")
    guide = files["CRATE-README.md"].decode()
    require(f'version = "{version}"' in guide and "```rust\n" in guide and
            files["src/lib.rs"].startswith(b'#![doc = include_str!("../CRATE-README.md")]'),
            "Update the crate guide and rustdoc for this version.")
    print(f"Checked {len(files)} files in {NAME} {version} at {revision}.", flush=True)
    return guide


def public(url):
    request = Request(url, headers={"User-Agent": f"{NAME}-release (https://github.com/soulsteads/{NAME})"})
    with urlopen(request, timeout=30) as response:
        require(response.status == 200 and response.geturl() == url, "Unexpected registry response.")
        data = response.read(MAX_SIZE + 1)
        require(len(data) <= MAX_SIZE, "Registry response exceeded the size limit.")
        return data


def available(version):
    """Require an existing crate, a new version, and agreement from the public API."""
    exists = "Already published. Use --verify to check the public package. Do not retry an upload."
    require(version != FIRST, exists)
    releases = [json.loads(line) for line in public(INDEX).splitlines()]
    require(releases and all(row["name"] == NAME for row in releases), "Unexpected public crate index.")
    require(all(row["vers"] != version for row in releases), exists)
    url = f"{API}/{version}"
    try:
        public(url)
    except HTTPError as error:
        error.close()
        if error.code == 404 and error.geturl() == url:
            return
        raise
    raise ValueError(exists)


def check_index(data, version, digest):
    versions = [json.loads(line) for line in data.splitlines()]
    entries = [p for p in versions if p["vers"] == version]
    require(len(entries) == 1 and entries[0]["name"] == NAME and entries[0]["yanked"] is False
            and entries[0]["cksum"] == digest, "The public index does not match the reviewed version and checksum.")


def run_example(guide, version, scratch, env, *, package=None, digest=None):
    """Run the same first example against the extracted package and the public release."""
    app = scratch / ("preview" if package else "consumer")
    (app / "src").mkdir(parents=True)
    check_config(app, env)
    path = f'path = {json.dumps(str(package))}, ' if package else ""
    (app / "Cargo.toml").write_text(f'''[package]
name = "connector-published-example"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
{NAME} = {{ {path}version = "={version}", default-features = false }}
''')
    (app / "src/main.rs").write_text(guide.split("```rust\n", 1)[1].split("```", 1)[0])
    if package:
        (app / "Cargo.lock").write_bytes((package / "Cargo.lock").read_bytes())
        command = ["cargo", "run", "--offline"]
    else:
        env = {**env, "CARGO_HOME": str(scratch / "consumer-cargo"), "CARGO_TARGET_DIR": str(app / "target")}
        subprocess.run(["cargo", "generate-lockfile"], cwd=app, env=env, check=True)
        deps = [p for p in tomllib.loads((app / "Cargo.lock").read_text())["package"] if p["name"] == NAME]
        require(len(deps) == 1 and deps[0]["version"] == version and deps[0].get("source") == SOURCE
                and deps[0].get("checksum") == digest, "The fresh Cargo lock does not identify this archive.")
        command = ["cargo", "run", "--locked"]
    result = subprocess.run(command, cwd=app, env=env, check=True, stdout=subprocess.PIPE, text=True)
    output = result.stdout.strip()
    require(output and f"The output is `{output}`" in guide, "The example output differs from the crate guide.")
    print(output, flush=True)


def verify(version, digest, revision, scratch, env):
    """Read the public archive and resolve an exact dependency in a new application."""
    for attempt in range(12):
        try:
            index = public(INDEX)
            if not any(json.loads(x)["vers"] == version for x in index.splitlines()):
                raise LookupError("Version not indexed yet.")
            check_index(index, version, digest)
            data = public(f"https://static.crates.io/crates/{NAME}/{NAME}-{version}.crate")
            break
        except (LookupError, URLError, TimeoutError) as error:
            if isinstance(error, HTTPError):
                error.close()
            if attempt == 11:
                raise ValueError("Registry has not confirmed the release. Recheck with --verify.") from None
            time.sleep(5)
    require(sha(data) == digest, "The public archive has a different digest.")
    guide = inspect_package(data, version, revision)
    run_example(guide, version, scratch, env, digest=digest)
    print(f"Verified {API}/{version}, public archive SHA-256 {digest}, and the README example.")


@contextmanager
def checkout(revision, directory, env):
    subprocess.run(["git", "worktree", "add", "--detach", directory, revision], cwd=ROOT, env=env, check=True)
    try:
        yield directory
    finally:
        subprocess.run(["git", "worktree", "remove", "--force", directory], cwd=ROOT, env=env, check=True)


def upload(source, env):
    require(sys.stdin.isatty(), "Run the upload from a terminal for hidden token entry.")
    check_config(source, env)
    with warnings.catch_warnings():
        warnings.simplefilter("error", getpass.GetPassWarning)
        token = getpass.getpass("Short-lived crates.io token (hidden): ").strip()
    require(token and not any(c.isspace() for c in token), "Missing or invalid token.")
    # Verification ran before prompting. Never execute a crate build under this credential.
    result = subprocess.run(["cargo", "publish", "--locked", "--all-features", "--no-verify",
                             "--registry", "crates-io"], cwd=source, env={**env, "CARGO_REGISTRY_TOKEN": token},
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout.replace(token.encode(), b"[redacted]").decode(errors="replace"), flush=True)
    if result.returncode:
        raise ValueError("Cargo did not confirm publication. Check the registry before taking further action.")


def check_first(version, revision, digest):
    if version == FIRST:
        require(revision == FIRST_REVISION and digest == FIRST_SHA256,
                "Version 0.3.0 requires the reviewed crates.io source and checksum.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", help="Full reviewed Git commit. Dry runs default to the current clean HEAD.")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Build and test without publishing (default)")
    mode.add_argument("--publish", metavar="VERSION", help="Upload once after checking this version and --sha256")
    mode.add_argument("--verify", metavar="VERSION", help="Check an existing public version without uploading")
    parser.add_argument("--sha256", help="Expected archive checksum from the dry run")
    args = parser.parse_args()
    if args.verify == FIRST:
        args.revision = args.revision or FIRST_REVISION
        args.sha256 = args.sha256 or FIRST_SHA256
    if (args.publish or args.verify) and not re.fullmatch(r"[a-f0-9]{64}", args.sha256 or ""):
        parser.error("--publish and --verify require --sha256 from the reviewed dry run")
    if (args.publish or args.verify) and not args.revision:
        parser.error("--publish and --verify require the reviewed --revision from the dry run")
    if args.publish and not sys.stdin.isatty():
        parser.error("--publish requires a terminal for hidden token entry")
    if args.revision is None:
        require(not subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT), "Commit or set --revision first.")
    revision = args.revision or subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    require(re.fullmatch("[0-9a-f]{40}", revision), "Expected a full Git revision.")
    with tempfile.TemporaryDirectory(prefix="connector-registry-") as temp:
        scratch = Path(temp)
        env = cargo_environment(scratch)
        if args.verify:
            require(re.fullmatch(r"\d+\.\d+\.\d+", args.verify), "Expected a release version.")
            check_first(args.verify, revision, args.sha256)
            return verify(args.verify, args.sha256, revision, scratch, env)
        with checkout(revision, scratch / "source", env) as source:
            check_config(source, env)
            check_notices(source)
            package = tomllib.loads((source / "Cargo.toml").read_text())["package"]
            version = package["version"]
            require(package["name"] == NAME and re.fullmatch(r"\d+\.\d+\.\d+", version)
                    and args.publish in (None, version), "Wrong package or requested version.")
            if args.publish:
                available(version)
            archive = scratch / "target" / "package" / f"{NAME}-{version}.crate"

            def run(*command):
                subprocess.run(command, cwd=source, env=env, check=True)

            run("cargo", "fetch", "--locked", "--quiet")
            run("cargo", "package", "--locked", "--all-features", "--registry", "crates-io")
            data = archive.read_bytes()
            guide = inspect_package(data, version, revision)
            digest = sha(data)
            require(args.sha256 in (None, digest), "The reviewed checksum differs from this build.")
            run_example(guide, version, scratch, env, package=archive.with_suffix(""))
            run("bash", "scripts/check-default-sdk.sh", archive)
            run("bash", "scripts/check-consumer.sh", archive)
            run("cargo", "test", "--offline", "--locked", "--all-features", "--doc")
            run("cargo", "publish", "--dry-run", "--locked", "--all-features", "--registry", "crates-io")
            require(sha(archive.read_bytes()) == digest, "The dry run changed the archive.")
            require(not subprocess.check_output(["git", "status", "--porcelain"], cwd=source, env=env),
                    "The source changed during qualification.")
            print(f"Qualified {NAME} {version} at {revision}\nSHA-256 {digest}", flush=True)
            if not args.publish:
                return
            available(version)
            upload(source, env)
        verify(version, digest, revision, scratch, env)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, EOFError, getpass.GetPassWarning, tarfile.TarError, subprocess.CalledProcessError) as error:
        sys.exit(f"Release stopped: {error}")
