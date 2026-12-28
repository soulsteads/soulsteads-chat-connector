# Reviewed Platform build-time components

This source bundle provides the shared pure Python release and ELF
projection helpers. It is not a Rust dependency and contains no runtime
fetch. The vendored files are exact committed public source from
[Platform ea2e08ec](https://github.com/soulsteads/soulsteads-platform/tree/ea2e08ec4a86508fa34d7a32b639c0ee8504b59a),
under Apache-2.0 (see the repository LICENSE and the preserved
soulsteads-platform.NOTICE beside the verified bundle).

The exact reviewed manifest SHA-256 is
1772100048a0da75c0a3257b41cf505bb62a2e31a5c0b190460bb51e3805b078.
The scripts verify the independent pin and both selected component hashes
before using the fixed local helper filenames. Existing native artifact
policy and qualification remain product-owned.

For a reviewed pin update, use the immutable
[Platform exporter ea2e08ec](https://github.com/soulsteads/soulsteads-platform/blob/ea2e08ec4a86508fa34d7a32b639c0ee8504b59a/tooling/component_bundle.py)
from a trusted local checkout, selecting python-release and
python-elf-projection in a new output directory. Independently review the
source commit, generated manifest pin and component identities. Update
the loader pin and test review pins explicitly as part of the reviewed
source change. No developer network access is needed for normal packaging
or verification of the committed bundle.

The reviewed `platform/` Git submodule and generated bundle share the
same exact commit. Fresh trusted CI uses
`bash scripts/verify-platform-source.sh` to validate the committed gitlink
and declaration before initializing only Platform, then checks the committed
snapshot against its public source with the canonical offline verifier.
For an already initialized clean reviewed checkout, run the canonical
`verify-consumer` command directly with the commit, selected components
and independent manifest digest above. Update the gitlink, generated
bundle, independent manifest pin and tests in the same reviewed commit.

A source archive, crate or installed release does not initialize the
submodule. It retains the generated build inputs and existing offline
product verification; no runtime or package-consumer fetch is required.
A Cargo Git-source consumer may initialize public Git submodules as part of
its normal source-fetch behavior; this is distinct from the standalone
registry archive and does not add a runtime dependency.

## Developer build helper

The `soulsteads-build/` snapshot uses a separate reviewed Platform component
pin, `cc6410ff3541553e01b439a13b464e6fe24d865a`. It contains only the shared
Bash build contract, Python artifact installer and component manifest. The
existing runtime Platform Gitlink and bundle remain unchanged. The source
verifier checks the fixed companion checksum and all three snapshot files.
The root `build.sh` works from the tracked source archive without fetching
Platform or initializing a submodule; Cargo may fetch its locked dependencies.
