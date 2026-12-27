"""Verify the pinned, build-owned Platform component snapshot before use.

The source checkout and ancestors must be trusted/exclusive. This is an
offline integrity check, not signature, publication or path authorization.
No Git checkout, network, registry or runtime dependency is required.
"""
from hashlib import sha256
import json
import os
from pathlib import Path
import runpy
import stat

BUNDLE = Path(__file__).resolve().parents[1] / "vendor/soulsteads-platform"
SOURCE_COMMIT = "ea2e08ec4a86508fa34d7a32b639c0ee8504b59a"
MANIFEST_SHA256 = "1772100048a0da75c0a3257b41cf505bb62a2e31a5c0b190460bb51e3805b078"
REPOSITORY = "https://github.com/soulsteads/soulsteads-platform"
SOURCES = {
    "python-release": "tooling/platform_release.py",
    "python-elf-projection": "tooling/platform_elf_projection.py",
}
MAX_BYTES = 1024 * 1024


def read_regular(path):
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        stream = os.fdopen(descriptor, "rb")
    except BaseException:
        os.close(descriptor)
        raise
    with stream:
        before = os.fstat(stream.fileno())
        if not stat.S_ISREG(before.st_mode) or before.st_nlink != 1 or not 0 < before.st_size <= MAX_BYTES:
            raise ValueError("Invalid Platform bundle file")
        data = stream.read(MAX_BYTES + 1)
        after = os.fstat(stream.fileno())
        identity = lambda s: (s.st_dev, s.st_ino, s.st_mode, s.st_nlink, s.st_size, s.st_mtime_ns, s.st_ctime_ns)
        if len(data) != before.st_size or identity(before) != identity(after) or identity(after) != identity(path.stat(follow_symlinks=False)):
            raise ValueError("Platform bundle file changed during verification")
        return data


def verify(bundle=BUNDLE):
    bundle = Path(bundle)
    if not bundle.is_dir() or bundle.is_symlink():
        raise ValueError("Expected a real Platform component directory")
    expected = {"components.json", *(Path(source).name for source in SOURCES.values())}
    if {p.name for p in bundle.iterdir()} != expected:
        raise ValueError("Unexpected Platform component file set")
    data = read_regular(bundle / "components.json")
    if sha256(data).hexdigest() != MANIFEST_SHA256:
        raise ValueError("Platform component manifest pin mismatch")
    manifest = json.loads(data)
    if (set(manifest) != {"schema_version", "repository", "source_commit", "components"}
            or type(manifest["schema_version"]) is not int or manifest["schema_version"] != 1
            or manifest["repository"] != REPOSITORY or manifest["source_commit"] != SOURCE_COMMIT
            or set(manifest["components"]) != set(SOURCES)):
        raise ValueError("Invalid Platform component manifest")
    for name, source in SOURCES.items():
        file = Path(source).name
        content = read_regular(bundle / file)
        if manifest["components"][name] != {
            "source": source, "file": file, "bytes": len(content), "sha256": sha256(content).hexdigest(),
        }:
            raise ValueError("Platform component identity mismatch")
    return manifest


def load_component(name):
    if name not in SOURCES:
        raise ValueError("Unknown Platform build component")
    verify(BUNDLE)
    return runpy.run_path(str(BUNDLE / Path(SOURCES[name]).name))
