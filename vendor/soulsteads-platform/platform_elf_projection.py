"""Pure dependency projection for bounded, trusted build-owned readelf text.

The product must independently qualify the release executable, select and
invoke the approved native tool, validate architecture/class/ABI policy,
and bound its output while capturing it. This function neither reads a file
nor runs a command, and is not a validator of the executable itself.
"""
import re


def project_needed_packages(
    elf, *, sonames, version_rules, abi_floor_markers, max_text_chars,
):
    """Map NEEDED entries to a fresh package set with selected version floors.

    Caller supplies the reviewed build-output text, SONAME allowlist, explicit
    (version prefix, package) rules, (prefix, marker, floor) ABI markers, and
    positive character bound; no implicit architecture, class, ABI/package
    mapping or ca-certificates policy. All policy parameters are trusted
    build-time constants, not extracted from the executable or end-user input.
    The original unknown-dependency refusal is preserved for build diagnostics.
    An oversized input is refused before regex processing; caller must also
    bound native capture (this post-capture check is not a streaming cap).
    """
    if type(max_text_chars) is not int or max_text_chars < 1:
        raise ValueError("readelf text limit must be positive")
    if len(elf) > max_text_chars:
        raise SystemExit("readelf text exceeded approved limit")
    needed = set(re.findall(r'\(NEEDED\).*?\[(.*?)\]', elf))
    if unknown := needed - sonames.keys():
        raise SystemExit('Unknown ELF dependencies: ' + ', '.join(sorted(unknown)))
    packages = {sonames[soname] for soname in needed}
    for prefix, package in version_rules:
        versions = re.findall(rf'\b{re.escape(prefix)}_([0-9]+(?:\.[0-9]+)+)\b', elf)
        for marker_prefix, marker, floor in abi_floor_markers:
            if prefix == marker_prefix and marker in elf:
                versions.append(floor)
        if versions and package in packages:
            floor = max(versions, key=lambda v: tuple(map(int, v.split('.'))))
            packages.remove(package)
            packages.add(f'{package} (>= {floor})')
    return packages
