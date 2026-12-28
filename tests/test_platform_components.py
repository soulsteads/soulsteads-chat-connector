"""Offline verification of the exact reviewed, vendored Platform bundle."""
from hashlib import sha256
from pathlib import Path
import runpy
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
S = runpy.run_path(str(ROOT / "scripts/platform_components.py"))
BUNDLE = ROOT / "vendor/soulsteads-platform"


class PlatformComponents(unittest.TestCase):
    def fixture(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        bundle = root / "components"
        shutil.copytree(BUNDLE, bundle)
        return bundle

    def test_exact_reviewed_manifest_and_component_bytes(self):
        # Independent immutable review pins, not read from components.json.
        self.assertEqual(sha256((BUNDLE / "components.json").read_bytes()).hexdigest(),
                         "3464979f72b68853d60ddc2e0a6bdc24c7763d9855e4554242b6330cadf0e167")
        manifest = S["verify"]()
        self.assertEqual(manifest["source_commit"], "83e1b0e108df37f720e9d1ab7f018fc092fa4a1c")
        for file, source, digest in [
            ("platform_release.py", "tooling/platform_release.py",
             "94167973b49de7e6d383ad2b15b32dca9109d2d417ea67bbbec956c2e2a4f0f1"),
            ("platform_elf_projection.py", "tooling/platform_elf_projection.py",
             "9a08e9813bcd0694e4fc21bb6aff1b25c890b7adaf9e7e5f3775da9312b56b22"),
        ]:
            info = next(x for x in manifest["components"].values() if x["file"] == file)
            self.assertEqual(info["source"], source)
            self.assertEqual(sha256((BUNDLE / file).read_bytes()).hexdigest(), digest)

    def test_manifest_and_component_tampering_refused(self):
        for file in ["components.json", "platform_release.py", "platform_elf_projection.py"]:
            with self.subTest(file=file):
                bundle = self.fixture()
                with (bundle / file).open("ab") as stream:
                    stream.write(b"\n# changed fixture\n")
                with self.assertRaises(ValueError):
                    S["verify"](bundle)

    def test_extra_missing_symlink_and_hardlink_refused(self):
        import os
        for mode in ["extra", "missing", "symlink", "hardlink"]:
            with self.subTest(mode=mode):
                bundle = self.fixture()
                file = bundle / "platform_release.py"
                outside = bundle.parent / "other"
                if mode == "extra":
                    (bundle / "extra").touch()
                elif mode == "missing":
                    file.unlink()
                else:
                    shutil.copyfile(file, outside)
                    file.unlink()
                    (file.symlink_to(outside) if mode == "symlink" else os.link(outside, file))
                with self.assertRaises((ValueError, OSError)):
                    S["verify"](bundle)

    def test_refuses_changed_bytes_before_loading_helper(self):
        from unittest.mock import patch
        bundle = self.fixture()
        with (bundle / "platform_release.py").open("ab") as stream:
            stream.write(b"\n# changed fixture\n")
        with patch.dict(S["load_component"].__globals__, {"BUNDLE": bundle}), \
                patch("runpy.run_path") as loader:
            with self.assertRaises(ValueError):
                S["load_component"]("python-release")
            loader.assert_not_called()

    def test_release_scripts_use_verified_helpers(self):
        release = runpy.run_path(str(ROOT / "scripts/release-manifest.py"))
        package = runpy.run_path(str(ROOT / "scripts/package-deb.py"))
        self.assertIn("pack", release["_PLATFORM"])
        self.assertIn("project_needed_packages", package["_PLATFORM_ELF"])
        with self.assertRaises(ValueError):
            S["load_component"]("unknown")


if __name__ == "__main__":
    unittest.main()
