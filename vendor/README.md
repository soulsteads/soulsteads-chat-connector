# Reviewed Platform build-time components

This source bundle provides the shared pure Python release and ELF
projection helpers. It is not a Rust dependency and contains no runtime
fetch. The vendored files are exact committed public source from
[Platform d036642e](https://github.com/soulsteads/soulsteads-platform/tree/d036642ebb17d26dd33fc299cff35f9639c768e2),
under Apache-2.0 (see the repository LICENSE and the preserved
soulsteads-platform.NOTICE beside the verified bundle).

The exact reviewed manifest SHA-256 is
237795bf563d06e1c787cdd9a6d8b2e620911f166f35718df9fffaa6f52561d7.
The scripts verify the independent pin and both selected component hashes
before using the fixed local helper filenames. Existing native artifact
policy and qualification remain product-owned.

For a reviewed pin update, use the immutable
[Platform exporter f9efef3e](https://github.com/soulsteads/soulsteads-platform/blob/f9efef3e5ef0945962360a83533f7fa8f66d9d33/tooling/component_bundle.py)
from a trusted local checkout, selecting python-release and
python-elf-projection in a new output directory. Independently review the
source commit, generated manifest pin and component identities. Update
the loader pin and test review pins explicitly as part of the reviewed
source change. No developer network access is needed for normal packaging
or verification of the committed bundle.
