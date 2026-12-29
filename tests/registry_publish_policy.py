#!/usr/bin/env python3
"""Offline fixtures only; never contact GitHub, a registry, or a chat provider."""
from hashlib import sha256
import json
from pathlib import Path
import runpy
import tempfile
import tomllib
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]
P = runpy.run_path(str(ROOT / "scripts/registry-publish-policy.py"))
SHA = "a" * 40
DIGEST = "b" * 64
ENV = {
    "EXPECTED_SHA": SHA,
    "EXPECTED_VERSION": "0.3.0",
    "NATIVE_RUN_ID": "12345",
    "NATIVE_RUN_ATTEMPT": "2",
    "GITHUB_EVENT_NAME": "workflow_dispatch",
    "GITHUB_RUN_ATTEMPT": "1",
    "GITHUB_REPOSITORY": P["REPO"],
    "GITHUB_REPOSITORY_ID": str(P["REPO_ID"]),
    "GITHUB_REF": "refs/heads/main",
    "GITHUB_WORKFLOW_REF": f"{P['REPO']}/{P['PUBLISH_WORKFLOW']}@refs/heads/main",
    "GITHUB_SHA": SHA,
    "GITHUB_WORKFLOW_SHA": SHA,
}
REQUEST = P["request_from"](ENV)
PACKAGE = {"name": P["PRODUCT"], "version": P["VERSION"]}
ENVIRONMENT = {
    "name": P["ENVIRONMENT"],
    "can_admins_bypass": False,
    "protection_rules": [{"type": "required_reviewers", "prevent_self_review": True,
                          "reviewers": [{"type": "User", "reviewer": {"id": 1}}]}],
    "deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True},
}
BRANCHES = {"total_count": 1, "branch_policies": [{"name": "main", "type": "branch"}]}
REPOSITORY = {"id": P["REPO_ID"], "full_name": P["REPO"], "private": False, "fork": False,
              "owner": {"login": "soulsteads", "type": "User"}}
ENV_SECRETS = [{"total_count": 1, "secrets": [{"name": P["SECRET_NAME"]}]}]
REPO_SECRETS = [{"total_count": 1, "secrets": [{"name": "OTHER_FIXTURE_SECRET"}]}]
RUN = {"id": 12345, "run_attempt": 2, "workflow_id": P["WORKFLOW_ID"],
       "name": "Native SDK release", "path": P["NATIVE_WORKFLOW"] + "@main",
       "event": "workflow_dispatch", "head_branch": "main", "head_sha": SHA,
       "status": "completed", "conclusion": "success",
       "repository": {"id": P["REPO_ID"]}, "head_repository": {"id": P["REPO_ID"]}}
ARTIFACT = {"id": 100, "name": REQUEST.artifact_name, "expired": False, "size_in_bytes": 1000,
            "digest": "sha256:" + DIGEST, "workflow_run": {"id": 12345, "head_branch": "main",
            "head_sha": SHA, "repository_id": P["REPO_ID"], "head_repository_id": P["REPO_ID"]}}


class PolicyTests(unittest.TestCase):
    def test_source_and_first_registry_version_match_the_qualified_notices(self):
        manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        self.assertEqual(manifest["package"]["version"], P["VERSION"])
        self.assertEqual([row["version"] for row in lock["package"]
                          if row["name"] == P["PRODUCT"]], [P["VERSION"]])
        self.assertIn(f'version = "={P["VERSION"]}"', (ROOT / P["PUBLISH_WORKFLOW"]).read_text())
        notices = (ROOT / "THIRD-PARTY-NOTICES").read_bytes()
        self.assertEqual((ROOT / "THIRD-PARTY-NOTICES.sha256").read_text().split(),
                         [sha256(notices).hexdigest(), "THIRD-PARTY-NOTICES"])
        for name in ["Cargo.toml", "Cargo.lock"]:
            digest = sha256((ROOT / name).read_bytes()).hexdigest()
            self.assertIn(f"{name} SHA-256: {digest}", notices.decode().splitlines())

    def test_exact_context_and_request(self):
        P["validate_context"](REQUEST, ENV, SHA, SHA, PACKAGE)
        for key, value in (("EXPECTED_SHA", "a" * 39), ("EXPECTED_VERSION", "0.2.0"),
                           ("NATIVE_RUN_ID", "123/456"), ("NATIVE_RUN_ATTEMPT", "0")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["request_from"](dict(ENV, **{key: value}))
        for key, value in (("GITHUB_EVENT_NAME", "pull_request"), ("GITHUB_RUN_ATTEMPT", "2"),
                           ("GITHUB_REPOSITORY", "fork/example"),
                           ("GITHUB_REPOSITORY_ID", "42"), ("GITHUB_REF", "refs/tags/v0.3.0"),
                           ("GITHUB_WORKFLOW_REF", "other.yml@main"), ("GITHUB_SHA", "b" * 40),
                           ("GITHUB_WORKFLOW_SHA", "b" * 40)):
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["validate_context"](REQUEST, dict(ENV, **{key: value}), SHA, SHA, PACKAGE)
        for checkout, remote, package in [("b" * 40, SHA, PACKAGE), (SHA, "b" * 40, PACKAGE),
                                           (SHA, SHA, dict(PACKAGE, version="0.2.0")),
                                           (SHA, SHA, dict(PACKAGE, name="other"))]:
            with self.subTest(checkout=checkout, remote=remote, package=package), self.assertRaises(ValueError):
                P["validate_context"](REQUEST, ENV, checkout, remote, package)

    def test_protected_environment_requires_review_and_exact_main(self):
        P["validate_environment"](ENVIRONMENT, BRANCHES)
        for changed in [dict(ENVIRONMENT, name="other"), dict(ENVIRONMENT, protection_rules=[]),
                        dict(ENVIRONMENT, can_admins_bypass=True),
                        dict(ENVIRONMENT, can_admins_bypass=None),
                        dict(ENVIRONMENT, can_admins_bypass=0),
                        dict(ENVIRONMENT, can_admins_bypass="false"),
                        {k: v for k, v in ENVIRONMENT.items() if k != "can_admins_bypass"},
                        dict(ENVIRONMENT, deployment_branch_policy=None),
                        dict(ENVIRONMENT, protection_rules=[{"type": "required_reviewers",
                                                            "prevent_self_review": False,
                                                            "reviewers": [{"type": "User"}]}]),
                        dict(ENVIRONMENT, protection_rules=[{"type": "required_reviewers",
                                                            "prevent_self_review": True, "reviewers": []}]),
                        dict(ENVIRONMENT, protection_rules=[{"type": "required_reviewers",
                                                            "prevent_self_review": True,
                                                            "reviewers": [{"type": "User"}]}])]:
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                P["validate_environment"](changed, BRANCHES)
        for branches in [{"total_count": 0, "branch_policies": []},
                         {"total_count": 1, "branch_policies": [{"name": "main", "type": "tag"}]},
                         {"total_count": 1, "branch_policies": [{"name": "*", "type": "branch"}]},
                         {"total_count": 2, "branch_policies": BRANCHES["branch_policies"] * 2}]:
            with self.subTest(branches=branches), self.assertRaises(ValueError):
                P["validate_environment"](ENVIRONMENT, branches)

    def test_secret_scope_requires_complete_verified_name_metadata(self):
        P["validate_secret_scope"](REPOSITORY, ENV_SECRETS, REPO_SECRETS)
        P["validate_secret_scope"](REPOSITORY, ENV_SECRETS, [{"total_count": 0, "secrets": []}])
        P["validate_secret_scope"](REPOSITORY, ENV_SECRETS, [
            {"total_count": 2, "secrets": [{"name": "FIRST_FIXTURE"}]},
            {"total_count": 2, "secrets": [{"name": "SECOND_FIXTURE"}]},
        ])
        for repo in [dict(REPOSITORY, id=42), dict(REPOSITORY, private=True), dict(REPOSITORY, fork=True),
                     dict(REPOSITORY, owner={"login": "soulsteads", "type": "Organization"}),
                     dict(REPOSITORY, owner={"login": "soulsteads"}), dict(REPOSITORY, owner=None)]:
            with self.subTest(repo=repo), self.assertRaises(ValueError):
                P["validate_secret_scope"](repo, ENV_SECRETS, REPO_SECRETS)
        for env_pages, repo_pages in [
            ([{"total_count": 0, "secrets": []}], REPO_SECRETS),
            ([], REPO_SECRETS),
            (ENV_SECRETS, []),
            (ENV_SECRETS, [{"message": "Resource not accessible by integration"}]),
            (ENV_SECRETS, [{"total_count": 2, "secrets": [{"name": "SOME_FIXTURE"}]}]),
            (ENV_SECRETS, [{"total_count": 1, "secrets": [{"name": P["SECRET_NAME"]}]}]),
            (ENV_SECRETS, [{"total_count": 2, "secrets": [{"name": "OTHER"}]},
                           {"total_count": 2, "secrets": [{"name": P["SECRET_NAME"].lower()}]}]),
            (ENV_SECRETS, [{"total_count": 2, "secrets": [{"name": "OTHER"}]},
                           {"total_count": 2, "secrets": [{"name": "OTHER"}]}]),
            (ENV_SECRETS, [{"total_count": 1, "secrets": [{}]}]),
            (ENV_SECRETS, [{"total_count": 1, "secrets": [None]}]),
        ]:
            with self.subTest(env_pages=env_pages, repo_pages=repo_pages), self.assertRaises(ValueError):
                P["validate_secret_scope"](REPOSITORY, env_pages, repo_pages)

    def test_native_run_and_artifact_must_be_exact(self):
        artifacts = {"total_count": 1, "artifacts": [ARTIFACT]}
        self.assertEqual(P["native_artifact"](REQUEST, RUN, artifacts), ARTIFACT)
        for key, value in [("id", 54321), ("run_attempt", 1), ("workflow_id", 99),
                           ("name", "Rust CI"), ("path", ".github/workflows/ci.yml@main"),
                           ("event", "pull_request"), ("head_branch", "feature"),
                           ("head_sha", "b" * 40), ("status", "in_progress"), ("conclusion", "failure"),
                           ("repository", {"id": 42}), ("head_repository", {"id": 42})]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["native_artifact"](REQUEST, dict(RUN, **{key: value}), artifacts)
        for key, value in [("name", "connector-verified-other-attempt-2"), ("expired", True),
                           ("digest", "sha256:bad"), ("size_in_bytes", 0),
                           ("size_in_bytes", P["MAX_AGGREGATE"] + 1),
                           ("workflow_run", dict(ARTIFACT["workflow_run"], head_sha="b" * 40)),
                           ("workflow_run", dict(ARTIFACT["workflow_run"], id=12346)),
                           ("workflow_run", dict(ARTIFACT["workflow_run"], head_repository_id=42))]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["native_artifact"](REQUEST, RUN, {"total_count": 1, "artifacts": [dict(ARTIFACT, **{key: value})]})
        with self.assertRaises(ValueError):
            P["native_artifact"](REQUEST, RUN, {"total_count": 2, "artifacts": [ARTIFACT, ARTIFACT]})

    def test_aggregate_digest_and_every_payload(self):
        names = P["RELEASE"]["expected_names"]("v0.3.0")
        payloads = {name: f"synthetic fixture bytes: {name}".encode() for name in names}
        manifest = "".join(f"{sha256(payloads[name]).hexdigest()}  {name}\n" for name in names).encode()
        with tempfile.TemporaryDirectory() as temporary:
            archive = Path(temporary) / "native.zip"

            def make_zip(data, sums=manifest):
                with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as z:
                    for name, payload in data.items():
                        z.writestr(name, payload)
                    z.writestr("SHA256SUMS", sums)
                raw = archive.read_bytes()
                return dict(ARTIFACT, size_in_bytes=len(raw), digest="sha256:" + sha256(raw).hexdigest())

            metadata = make_zip(payloads)
            self.assertEqual(P["verify_aggregate"](REQUEST, metadata, archive),
                             sha256(payloads[P["CRATE"]]).hexdigest())
            for changed in [dict(metadata, digest="sha256:" + "0" * 64),
                            dict(metadata, size_in_bytes=metadata["size_in_bytes"] + 1)]:
                with self.assertRaises(ValueError):
                    P["verify_aggregate"](REQUEST, changed, archive)
            for data, sums in [(dict(payloads, **{P["CRATE"]: b"changed"}), manifest),
                               ({k: v for k, v in payloads.items() if k != P["CRATE"]}, manifest),
                               (dict(payloads, **{"../unexpected": b"safe synthetic test"}), manifest),
                               (payloads, manifest.replace(b"\n", b"", 1))]:
                with self.subTest(sums=sums == manifest, files=len(data)), self.assertRaises(ValueError):
                    P["verify_aggregate"](REQUEST, make_zip(data, sums), archive)
            crate = Path(temporary) / "candidate.crate"
            crate.write_bytes(payloads[P["CRATE"]])
            P["verify_local_crate"](crate, sha256(crate.read_bytes()).hexdigest())
            with self.assertRaises(ValueError):
                P["verify_local_crate"](crate, DIGEST)

    def test_registry_index_and_consumer_lock_are_exact(self):
        entry = {"name": P["PRODUCT"], "vers": "0.3.0", "cksum": DIGEST, "yanked": False}
        P["verify_index"](json.dumps(entry).encode(), DIGEST)
        with self.assertRaises(ValueError):
            P["verify_index"](json.dumps(dict(entry, cksum="")).encode(), "")
        for key, value in [("name", "other"), ("vers", "0.2.0"), ("cksum", "0" * 64), ("yanked", True)]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["verify_index"](json.dumps(dict(entry, **{key: value})).encode(), DIGEST)
        lock_entry = {"name": P["PRODUCT"], "version": "0.3.0", "checksum": DIGEST,
                      "source": "registry+https://github.com/rust-lang/crates.io-index"}
        P["verify_consumer_lock"]({"package": [lock_entry]}, DIGEST)
        with self.assertRaises(ValueError):
            P["verify_consumer_lock"]({"package": [dict(lock_entry, checksum="")]}, "")
        for key, value in [("version", "0.2.0"), ("checksum", "0" * 64), ("source", "git+fixture")]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                P["verify_consumer_lock"]({"package": [dict(lock_entry, **{key: value})]}, DIGEST)

    def test_release_guide_matches_the_generated_asset_names(self):
        guide = (ROOT / "docs/RELEASES.md").read_text()
        for name in P["RELEASE"]["expected_names"]("v" + P["VERSION"]):
            self.assertIn(name, guide)

    def test_manual_dispatch_qualifies_without_requesting_publication_by_default(self):
        workflow = (ROOT / P["PUBLISH_WORKFLOW"]).read_text()
        option = workflow.split("      publish:\n", 1)[1].split("      expected_sha:", 1)[0]
        self.assertIn("type: boolean", option)
        self.assertIn("default: false", option)
        for job in ["qualify", "credential_scope", "publish", "verify"]:
            with self.subTest(job=job):
                block = workflow.split("\n  " + job + ":\n", 1)[1]
                condition = block.split("    if: ", 1)[1].splitlines()[0]
                if job == "qualify":
                    self.assertNotIn("inputs.publish", condition)
                else:
                    self.assertIn("inputs.publish == true &&", condition)

    def test_workflow_manual_and_single_secret_step(self):
        workflow = (ROOT / P["PUBLISH_WORKFLOW"]).read_text()
        self.assertIn("  workflow_dispatch:\n", workflow)
        self.assertNotIn("  pull_request:", workflow)
        self.assertNotIn("  push:", workflow)
        self.assertNotIn("  release:", workflow)
        self.assertEqual(workflow.count("${{ secrets.CHAT_CONNECTOR_FIRST_PUBLISH_TOKEN }}"), 1)
        self.assertIn("environment: crates-io-first-publish", workflow)
        self.assertIn("needs: [qualify, credential_scope]", workflow)
        self.assertIn("needs.credential_scope.result == 'success'", workflow)
        self.assertIn("cargo publish --dry-run --locked --all-features --registry crates-io", workflow)
        self.assertIn("cargo publish --locked --all-features --no-verify --registry crates-io", workflow)
        self.assertNotIn("id-token: write", workflow)


if __name__ == "__main__":
    unittest.main(verbosity=2)
