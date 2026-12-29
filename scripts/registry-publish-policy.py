#!/usr/bin/env python3
"""Fail-closed, credential-free checks for the first Chat Connector registry release."""
import argparse
from dataclasses import dataclass
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import re
import runpy
import stat
import subprocess
import tempfile
import time
import tomllib
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen
import zipfile

PRODUCT = "soulsteads-chat-connector"
REPO = f"soulsteads/{PRODUCT}"
REPO_ID = 1500199827
WORKFLOW_ID = 461904646  # Native SDK release in this repository.
VERSION = "0.3.0"  # First publish only; later releases use a separate trusted publisher.
# Cargo records the checkout revision in .cargo_vcs_info.json. The reviewed SDK
# must remain byte-identical even when the publishing workflow itself changes.
RELEASE_ID = "502169126"
RELEASE_SHA = "c2e849d48042e76bca682f05923e3995002ee60e"
RELEASE_TAG_OBJECT = "3223f80037f36a81a8a18769591eea27a9389708"
RELEASE_CRATE_SHA256 = "d390704115a086631bb6633fea6563fdd6f13c6eda09fc45adf8f0ca5513fd84"
NATIVE_RUN = ("52494174365", "1")
ENVIRONMENT = "crates-io-first-publish"
SECRET_NAME = "CHAT_CONNECTOR_FIRST_PUBLISH_TOKEN"
NATIVE_WORKFLOW = ".github/workflows/release.yml"
PUBLISH_WORKFLOW = ".github/workflows/publish-crate.yml"
CRATE = f"{PRODUCT}-{VERSION}.crate"
INDEX_URL = f"https://index.crates.io/so/ul/{PRODUCT}"
API_URL = f"https://crates.io/api/v1/crates/{PRODUCT}"
CRATE_URL = f"https://static.crates.io/crates/{PRODUCT}/{CRATE}"
MAX_AGGREGATE = 512 * 1024 * 1024
MAX_CRATE = 10 * 1024 * 1024
RELEASE = runpy.run_path(str(Path(__file__).with_name("release-manifest.py")))


@dataclass(frozen=True)
class Publication:
    sha: str
    version: str
    run_id: str
    attempt: str

    @property
    def artifact_name(self):
        return f"connector-verified-{self.sha}-attempt-{self.attempt}"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def request_from(env):
    request = Publication(*(env.get(key, "") for key in (
        "EXPECTED_SHA", "EXPECTED_VERSION", "NATIVE_RUN_ID", "NATIVE_RUN_ATTEMPT")))
    require(re.fullmatch(r"[0-9a-f]{40}", request.sha), "Expected a full commit SHA.")
    require(request.version == VERSION, "This workflow is restricted to first publication of v0.3.0.")
    for value in (request.run_id, request.attempt):
        require(re.fullmatch(r"[1-9][0-9]{0,18}", value), "Expected a positive native run ID and attempt.")
    return request


def validate_context(request, env, checkout, remote, package):
    require(env.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
            and env.get("GITHUB_RUN_ATTEMPT") == "1"
            and env.get("GITHUB_REPOSITORY") == REPO
            and env.get("GITHUB_REPOSITORY_ID") == str(REPO_ID)
            and env.get("GITHUB_REF") == "refs/heads/main"
            and env.get("GITHUB_WORKFLOW_REF") == f"{REPO}/{PUBLISH_WORKFLOW}@refs/heads/main",
            "Only a fresh upstream main manual first-publish workflow is permitted.")
    require(checkout == remote == env.get("GITHUB_SHA")
            == env.get("GITHUB_WORKFLOW_SHA") == request.sha,
            "Workflow, checkout, expected SHA and current upstream main must match.")
    require(package.get("name") == PRODUCT and package.get("version") == request.version,
            "The package name/version does not match the publication request.")


def release_request(workflow):
    require(workflow.version == VERSION and (workflow.run_id, workflow.attempt) == NATIVE_RUN,
            "Use the reviewed v0.3.0 native run and attempt.")
    return Publication(RELEASE_SHA, VERSION, *NATIVE_RUN)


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


def validate_environment(environment, policies):
    require(environment.get("name") == ENVIRONMENT, "Expected the dedicated publishing environment.")
    rule = [r for r in environment.get("protection_rules", []) if r.get("type") == "required_reviewers"]
    require(len(rule) == 1 and rule[0].get("prevent_self_review") is True
            and bool(rule[0].get("reviewers"))
            and all(r.get("type") in ("User", "Team") and type((r.get("reviewer") or {}).get("id")) is int
                    and r["reviewer"]["id"] > 0 for r in rule[0]["reviewers"]),
            "Require a configured reviewer other than the initiator.")
    require(environment.get("can_admins_bypass") is False,
            "The environment API must explicitly confirm administrator bypass is disabled.")
    policy = environment.get("deployment_branch_policy") or {}
    require(policy.get("protected_branches") is False and policy.get("custom_branch_policies") is True,
            "Publishing requires selected branch policies, not all protected branches.")
    entries = policies.get("branch_policies", [])
    require(policies.get("total_count") == 1 and len(entries) == 1
            and entries[0].get("name") == "main" and entries[0].get("type") == "branch",
            "The publishing environment must permit only the main branch, never tags.")


def secret_names(pages):
    """Require a successful, complete metadata listing; never inspect or print values."""
    require(isinstance(pages, list) and bool(pages) and all(isinstance(page, dict) for page in pages),
            "Secret name metadata listing is missing.")
    total = pages[0].get("total_count")
    require(type(total) is int and total >= 0, "Secret name metadata count is missing.")
    names = []
    for page in pages:
        require(page.get("total_count") == total and isinstance(page.get("secrets"), list),
                "Incomplete secret name metadata listing.")
        for metadata in page["secrets"]:
            require(isinstance(metadata, dict), "Secret name metadata is invalid.")
            name = metadata.get("name")
            require(isinstance(name, str) and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name),
                    "Secret name metadata is invalid.")
            names.append(name.upper())
    require(len(names) == total and len(set(names)) == total,
            "Secret name metadata listing is incomplete or ambiguous.")
    return set(names)


def validate_user_owned_repository(repository):
    require(isinstance(repository, dict), "Exact public repository metadata is missing.")
    owner = repository.get("owner") or {}
    require(isinstance(owner, dict), "Repository ownership metadata is missing.")
    # This repository is directly user-owned; organization secrets cannot apply.
    # A future transfer or ambiguous ownership requires a separate reviewed policy.
    require(repository.get("id") == REPO_ID and repository.get("full_name") == REPO
            and repository.get("private") is False and repository.get("fork") is False
            and owner.get("login") == REPO.split("/", 1)[0] and owner.get("type") == "User",
            "Cannot establish exact public user-owned repository and absence of organization secret scope.")


def validate_secret_scope(repository, environment_pages, repository_pages):
    validate_user_owned_repository(repository)
    require(SECRET_NAME in secret_names(environment_pages),
            "The dedicated environment secret name is not verified.")
    require(SECRET_NAME not in secret_names(repository_pages),
            "A same-name repository secret could fall back into the protected job.")


def native_artifact(request, run, artifacts):
    require(str(run.get("id")) == request.run_id and str(run.get("run_attempt")) == request.attempt
            and run.get("workflow_id") == WORKFLOW_ID and run.get("name") == "Native SDK release"
            and run.get("path") in (NATIVE_WORKFLOW, NATIVE_WORKFLOW + "@main", NATIVE_WORKFLOW + "@refs/heads/main")
            and run.get("event") == "workflow_dispatch" and run.get("head_branch") == "main"
            and run.get("head_sha") == request.sha and run.get("status") == "completed"
            and run.get("conclusion") == "success"
            and (run.get("repository") or {}).get("id") == REPO_ID
            and (run.get("head_repository") or {}).get("id") == REPO_ID,
            "Native release must be the latest successful exact-main manual run attempt.")
    entries = artifacts.get("artifacts", [])
    require(artifacts.get("total_count") == 1 and len(entries) == 1,
            "Expected exactly one aggregate artifact for that run and attempt.")
    item = entries[0]
    source = item.get("workflow_run") or {}
    require(item.get("name") == request.artifact_name and item.get("expired") is False
            and str(source.get("id")) == request.run_id and source.get("head_branch") == "main"
            and source.get("head_sha") == request.sha and source.get("repository_id") == REPO_ID
            and source.get("head_repository_id") == REPO_ID,
            "Aggregate artifact is not bound to the verified native release run.")
    require(type(item.get("id")) is int and item["id"] > 0
            and type(item.get("size_in_bytes")) is int and 0 < item["size_in_bytes"] <= MAX_AGGREGATE
            and re.fullmatch(r"sha256:[0-9a-f]{64}", item.get("digest") or ""),
            "Aggregate artifact lacks a bounded size or exact recorded digest.")
    return item


def verify_aggregate(request, artifact, archive):
    require(archive.stat().st_size == artifact["size_in_bytes"], "Artifact size differs from GitHub's recorded size.")
    with archive.open("rb") as stream:
        require("sha256:" + file_digest(stream, "sha256").hexdigest() == artifact["digest"],
                "Artifact ZIP digest differs from GitHub's recorded digest.")
    expected = RELEASE["expected_names"](f"v{request.version}")
    with zipfile.ZipFile(archive) as bundle:
        entries = bundle.infolist()
        require(sorted(info.filename for info in entries) == sorted([*expected, "SHA256SUMS"]),
                "Aggregate must contain exactly seven expected payloads and its checksum manifest.")
        require(sum(info.file_size for info in entries) <= MAX_AGGREGATE, "Aggregate expands beyond the permitted size.")
        for info in entries:
            require(not info.is_dir() and info.file_size > 0 and
                    stat.S_IFMT(info.external_attr >> 16) in (0, stat.S_IFREG),
                    "Aggregate requires nonempty regular files only.")
        require(bundle.getinfo("SHA256SUMS").file_size <= 8192, "Checksum manifest is oversized.")
        require(bundle.getinfo(CRATE).file_size <= MAX_CRATE, "Source crate exceeds registry size limit.")
        sums = RELEASE["read_manifest"](bundle.read("SHA256SUMS"), expected)
        for name, digest in sums.items():
            with bundle.open(name) as payload:
                require(file_digest(payload, "sha256").hexdigest() == digest, "Native aggregate payload digest mismatch.")
    return sums[CRATE]


def verify_local_crate(path, digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "Expected a qualified source crate digest.")
    require(path.is_file() and not path.is_symlink() and 0 < path.stat().st_size <= MAX_CRATE,
            "Expected a regular bounded source crate.")
    with path.open("rb") as stream:
        require(file_digest(stream, "sha256").hexdigest() == digest,
                "Locally packaged crate differs from the verified native release artifact.")


def verify_index(data, digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "Expected the qualified source digest.")
    entries = [json.loads(line) for line in data.splitlines()]
    require(len(entries) == 1 and entries[0].get("name") == PRODUCT
            and entries[0].get("vers") == VERSION and entries[0].get("yanked") is False
            and entries[0].get("cksum") == digest,
            "Registry index does not identify the qualified, non-yanked first release.")


def verify_consumer_lock(data, digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "Expected the qualified source digest.")
    entries = [p for p in data.get("package", []) if p.get("name") == PRODUCT]
    require(len(entries) == 1 and entries[0].get("version") == VERSION
            and entries[0].get("source") == "registry+https://github.com/rust-lang/crates.io-index"
            and entries[0].get("checksum") == digest,
            "Fresh consumer did not resolve the exact crates.io release and checksum.")


def gh_json(endpoint):
    return json.loads(subprocess.check_output(["gh", "api", "--method", "GET", endpoint], timeout=30))


def check_context(request):
    checkout = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True, timeout=10).strip()
    remote_line = subprocess.check_output(["git", "ls-remote", f"https://github.com/{REPO}.git",
                                           "refs/heads/main"], text=True, timeout=25).strip()
    require(remote_line == f"{request.sha}\trefs/heads/main", "Public main no longer matches the requested commit.")
    package = tomllib.loads(Path("Cargo.toml").read_text())["package"]
    validate_context(request, os.environ, checkout, remote_line.split()[0], package)
    source = release_request(request)
    require(not subprocess.check_output(["git", "status", "--porcelain"], timeout=10), "Release checkout must be clean.")
    notices = Path("THIRD-PARTY-NOTICES").read_bytes()
    require(Path("THIRD-PARTY-NOTICES.sha256").read_text() == sha256(notices).hexdigest() + "  THIRD-PARTY-NOTICES\n",
            "Third-party notices checksum does not match.")
    for file in ("Cargo.toml", "Cargo.lock"):
        require(f"{file} SHA-256: {sha256(Path(file).read_bytes()).hexdigest()}".encode() in notices.splitlines(),
                "Source manifest or lockfile does not match dependency notices.")
    check_published_source()
    return source


def check_environment():
    endpoint = f"repos/{REPO}/environments/{ENVIRONMENT}"
    validate_environment(gh_json(endpoint), gh_json(endpoint + "/deployment-branch-policies?per_page=100"))


def gh_metadata_pages(endpoint):
    try:
        return json.loads(subprocess.check_output(
            ["gh", "api", "--method", "GET", "--paginate", "--slurp", endpoint],
            stderr=subprocess.DEVNULL, timeout=30))
    except (subprocess.SubprocessError, json.JSONDecodeError, OSError):
        raise ValueError("Cannot verify complete secret-name metadata with the current read-only credential; use the local maintainer handoff.") from None


def check_secret_scope():
    repository = gh_json(f"repos/{REPO}")
    validate_user_owned_repository(repository)
    endpoint = f"repos/{REPO}/environments/{ENVIRONMENT}/secrets?per_page=100"
    # Successful complete metadata lists only. A 403/404 or unknown permission
    # is NOT evidence of absence. Do not print any returned names or values.
    validate_secret_scope(repository, gh_metadata_pages(endpoint),
                          gh_metadata_pages(f"repos/{REPO}/actions/secrets?per_page=100"))
    print("Verified dedicated environment secret scope and absence of a repository or organization fallback.")


def public_request(url):
    return Request(url, headers={"User-Agent": "soulsteads-chat-connector-release/0.3.0"})


def check_unpublished():
    for url in (API_URL, INDEX_URL):
        try:
            with urlopen(public_request(url), timeout=15):
                raise ValueError("The crate name is already registered; first publication is not permitted.")
        except HTTPError as exc:
            require(exc.code == 404 and exc.geturl() == url, "Could not establish that the crate is unpublished.")


def qualify(workflow):
    request = check_context(workflow)
    check_unpublished()
    endpoint = f"repos/{REPO}/actions/runs/{request.run_id}"
    run = gh_json(endpoint)
    artifacts = gh_json(endpoint + f"/artifacts?name={request.artifact_name}&per_page=100")
    artifact = native_artifact(request, run, artifacts)
    with tempfile.TemporaryDirectory() as temporary:
        archive = Path(temporary) / "aggregate.zip"
        with archive.open("xb") as destination:
            subprocess.run(["gh", "api", "--method", "GET", f"repos/{REPO}/actions/artifacts/{artifact['id']}/zip"],
                           stdout=destination, check=True, timeout=240)
        digest = verify_aggregate(request, artifact, archive)
    require(digest == RELEASE_CRATE_SHA256, "Native aggregate differs from the reviewed source crate.")
    with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="ascii") as output:
        output.write(f"crate_sha256={digest}\n")
    print("Qualified exact-main native release aggregate and source crate checksums.")


def read_public(url, limit):
    with urlopen(public_request(url), timeout=30) as response:
        require(response.status == 200 and response.geturl() == url, "Unexpected public registry response.")
        data = response.read(limit + 1)
        require(len(data) <= limit, "Public registry response exceeds its size limit.")
        return data


def verify_registry(digest):
    require(re.fullmatch(r"[0-9a-f]{64}", digest), "Expected the qualified source digest.")
    for attempt in range(12):
        try:
            index = read_public(INDEX_URL, 1024 * 1024)
            break
        except (HTTPError, URLError, TimeoutError):
            if attempt == 11:
                raise ValueError("Registry index has not confirmed the release.") from None
            time.sleep(5)
    verify_index(index, digest)
    source = read_public(CRATE_URL, MAX_CRATE)
    require(sha256(source).hexdigest() == digest, "Registry archive does not match the qualified source crate.")
    print("Registry index and downloaded crate match the qualified source digest.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("qualify")
    commands.add_parser("check-protected")
    commands.add_parser("check-secret-scope")
    commands.add_parser("check-unpublished")
    prepare = commands.add_parser("prepare-source")
    prepare.add_argument("directory", type=Path)
    check = commands.add_parser("check-package")
    check.add_argument("crate", type=Path)
    commands.add_parser("verify-registry")
    check_lock = commands.add_parser("check-consumer-lock")
    check_lock.add_argument("lock", type=Path)
    args = parser.parse_args()
    try:
        if args.command == "qualify":
            qualify(request_from(os.environ))
        elif args.command == "check-protected":
            check_context(request_from(os.environ))
            check_environment()
            check_secret_scope()
            check_unpublished()
        elif args.command == "check-secret-scope":
            check_secret_scope()
        elif args.command == "check-unpublished":
            check_unpublished()
            print("The crate name is not registered in the public registry or sparse index.")
        elif args.command == "prepare-source":
            prepare_source(args.directory)
        else:
            digest = os.environ.get("EXPECTED_CRATE_SHA256", "")
            if args.command == "check-package":
                require(digest == RELEASE_CRATE_SHA256, "Expected the reviewed source crate checksum.")
                verify_local_crate(args.crate, digest)
            elif args.command == "verify-registry":
                verify_registry(digest)
            else:
                verify_consumer_lock(tomllib.loads(args.lock.read_text()), digest)
    except (ValueError, OSError, subprocess.SubprocessError, zipfile.BadZipFile, KeyError, TypeError, AttributeError) as exc:
        # Never dump environment values, GitHub responses, credentials or provider bodies.
        if type(exc) is ValueError:
            parser.error(str(exc))
        parser.error("Publication qualification could not verify a required input.")


if __name__ == "__main__":
    main()
