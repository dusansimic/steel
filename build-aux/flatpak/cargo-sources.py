#!/usr/bin/env python3
"""Writes the crates of Cargo.lock as sources for the Flatpak build, which has no
network. With --check, it only fails when the file is not up to date."""

import json
import sys
import tomllib
from pathlib import Path

LOCK = Path(__file__).resolve().parents[2] / "Cargo.lock"
OUTPUT = Path(__file__).with_name("cargo-sources.json")
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
# flatpak-builder builds the module `steel` in /run/build/steel.
CONFIG = """[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "/run/build/steel/cargo/vendor"
"""


def inline(contents, dest, filename):
    return {
        "type": "inline",
        "contents": contents,
        "dest": dest,
        "dest-filename": filename,
    }


def sources():
    for package in tomllib.loads(LOCK.read_text())["package"]:
        source = package.get("source")
        if source is None:
            # A crate of this repository.
            continue
        name, version = package["name"], package["version"]
        if source != REGISTRY:
            sys.exit(f"cargo-sources.py: {name} does not come from crates.io")
        checksum = package["checksum"]
        directory = f"cargo/vendor/{name}-{version}"
        yield {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": checksum,
            "dest": directory,
        }
        # Cargo reads this file in a vendored crate.
        yield inline(
            json.dumps({"package": checksum, "files": {}}),
            directory,
            ".cargo-checksum.json",
        )
    yield inline(CONFIG, "cargo", "config.toml")


def main():
    text = json.dumps(list(sources()), indent=2) + "\n"
    if sys.argv[1:] != ["--check"]:
        OUTPUT.write_text(text)
    elif not OUTPUT.exists() or OUTPUT.read_text() != text:
        sys.exit(
            "cargo-sources.json does not agree with Cargo.lock. "
            "Run `mise run flatpak:sources`."
        )


if __name__ == "__main__":
    main()
