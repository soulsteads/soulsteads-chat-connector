#!/usr/bin/env python3
"""Reproduce and check the historical GitHub v0.3.0 SDK without registry access."""
import argparse
from hashlib import file_digest
import json
from pathlib import Path
import re
import runpy
import subprocess

PRODUCT = "soulsteads-chat-connector"
REPO = f"soulsteads/{PRODUCT}"
VERSION = "0.3.0"
RELEASE_ID = "502169126"
RELEASE_SHA = "c2e849d48042e76bca682f05923e3995002ee60e"
RELEASE_TAG_OBJECT = "3223f80037f36a81a8a18769591eea27a9389708"
RELEASE_CRATE_SHA256 = "d390704115a086631bb6633fea6563fdd6f13c6eda09fc45adf8f0ca5513fd84"
CRATE = f"{PRODUCT}-{VERSION}.crate"
MAX_CRATE = 10 * 1024 * 1024
RELEASE = runpy.run_path(str(Path(__file__).with_name("release-manifest.py")))


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_published_source():
    tag = f"v{VERSION}"
    ref = gh_json(f"repos/{REPO}/git/ref/tags/{tag}")["object"]
    require(ref["type"] == "tag" and ref["sha"] == RELEASE_TAG_OBJECT,
            "The public annotated release tag has changed.")
    RELEASE["verify_published"](tag, REPO, RELEASE_ID, RELEASE_SHA)
    assets = gh_json(f"repos/{REPO}/releases/{RELEASE_ID}/assets?per_page=100")
    require([item["digest"] for item in assets if item["name"] == CRATE]
            == ["sha256:" + RELEASE_CRATE_SHA256], "Published source crate digest has changed.")


def prepare_source(destination):
    """Create a fresh worktree outside the workflow checkout, with no registry credentials."""
    require(destination.is_absolute() and not destination.exists()
            and not destination.resolve().is_relative_to(Path.cwd().resolve()),
            "Expected a new absolute directory outside the policy checkout.")
    tag = f"refs/tags/v{VERSION}"
    refs = subprocess.check_output(["git", "rev-parse", tag, tag + "^{commit}"],
                                   text=True, timeout=10).splitlines()
    require(refs == [RELEASE_TAG_OBJECT, RELEASE_SHA], "Local release tag has changed.")
    subprocess.run(["git", "merge-base", "--is-ancestor", RELEASE_SHA, "HEAD"], check=True, timeout=30)
    subprocess.run(["git", "worktree", "add", "--detach", str(destination), RELEASE_SHA],
                   check=True, timeout=60)
    print(f"Prepared reviewed SDK source at {RELEASE_SHA}.")


def verify_local_crate(path, digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "Expected a qualified source crate digest.")
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= MAX_CRATE,
            "Expected a regular bounded source crate.")
    with path.open("rb") as stream:
        require(file_digest(stream, "sha256").hexdigest() == digest,
                "Locally packaged crate differs from the verified native release artifact.")


def gh_json(endpoint):
    return json.loads(subprocess.check_output(["gh", "api", "--method", "GET", endpoint], timeout=30))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check-published", help="Check the original annotated tag and GitHub assets")
    prepare = commands.add_parser("prepare-source")
    prepare.add_argument("directory", type=Path)
    check = commands.add_parser("check-package")
    check.add_argument("crate", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "check-published":
            check_published_source()
        elif args.command == "prepare-source":
            prepare_source(args.directory)
        else:
            verify_local_crate(args.crate, RELEASE_CRATE_SHA256)
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError) as exc:
        parser.error(str(exc) if type(exc) is ValueError else "Could not verify the original GitHub release.")


if __name__ == "__main__":
    main()
