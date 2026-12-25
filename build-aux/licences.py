#!/usr/bin/env python3
"""Writes data/licences.txt: the notices of all software of other projects that
is in the release program and the module. With --check, it only fails when the
file is not up to date.

It reads the licence files of the crates that Cargo downloaded, so it needs no
other tool and no network after `cargo fetch`."""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "data" / "licences.txt"
TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu")
LICENCE_FILE = re.compile(
    r"(licen[cs]e|copying|copyright|notice|unlicense)", re.IGNORECASE
)
# Crates of the standard library that are not in a release program.
NOT_LINKED = {
    "getopts",
    "proc_macro",
    "profiler_builtins",
    "rustc_literal_escaper",
    "sysroot",
    "test",
}
RULE = "=" * 78


def run(*command):
    return subprocess.run(
        command, cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout


def release_crates():
    """The crates from other projects in the release program, as
    (name, version, metadata). Proc macros run only during the build."""
    crates = {}
    for target in TARGETS:
        cargo = ("cargo", "tree", "--locked", "--package", "steel", "--target", target)
        tree = run(*cargo, "--edges", "normal,no-proc-macro", "--prefix", "none")
        used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
        cargo = ("cargo", "metadata", "--locked", "--format-version", "1")
        metadata = json.loads(run(*cargo, "--filter-platform", target))
        for package in metadata["packages"]:
            name, version = package["name"], package["version"]
            # The crates of this repository have no source.
            if package["source"] and (name, f"v{version}") in used:
                crates[name, version] = package
    return [(name, version, crates[name, version]) for name, version in sorted(crates)]


def clean(text):
    """The same text for all kinds of line ends."""
    lines = (line.rstrip() for line in text.replace("\r\n", "\n").split("\n"))
    return "\n".join(lines).strip("\n")


def section(title, *parts):
    return "\n\n".join([f"{RULE}\n{title}\n{RULE}", *parts])


def rust_licence(name):
    sysroot = Path(run("rustc", "--print", "sysroot").strip())
    return clean((sysroot / "share/doc/rust/licenses" / f"{name}.txt").read_text())


def crate_sections():
    # Many crates have the same words, so each text shows one time. Some differ
    # only in their line breaks or in the address of the Apache License.
    texts = {}
    without_file = []
    for name, version, package in release_crates():
        directory = Path(package["manifest_path"]).parent
        files = sorted(
            path
            for path in directory.rglob("*")
            if path.is_file() and LICENCE_FILE.match(path.name)
        )
        for path in files:
            text = clean(path.read_text(encoding="utf-8", errors="replace"))
            words = " ".join(text.split()).replace("https://", "http://")
            _, users = texts.setdefault(words, (text, []))
            users.append(f"{name} {version} ({path.relative_to(directory)})")
        if not files:
            without_file.append((name, version, package))
    for text, users in texts.values():
        yield section("\n".join(users), text)

    if not without_file:
        return
    users = []
    for name, version, package in without_file:
        if "MIT" not in (package["license"] or ""):
            sys.exit(f"licences.py: {name} has no licence file and is not MIT")
        authors = ", ".join(package["authors"])
        users.append(f"{name} {version}, {package['license']}, by {authors}")
    # The standard text, without its line for the copyright holder.
    mit = rust_licence("MIT")
    yield section(
        "These crates have no licence file. Their licence is MIT.",
        "\n".join(users),
        mit[mit.index("Permission is hereby") :],
    )


def standard_library_section():
    libraries = Path(run("rustc", "--print", "target-libdir").strip())
    names = sorted(
        name
        for name in (
            path.name.removeprefix("lib").rsplit("-", 1)[0]
            for path in libraries.glob("*.rlib")
        )
        if name not in NOT_LINKED and not name.startswith("rustc_std_workspace")
    )
    return section(
        "The Rust standard library",
        "Copyright (c) The Rust Project Developers and the authors of the crates\n"
        "in the library. Steel uses it under the Apache License 2.0. Parts of it\n"
        "are under the LLVM exception and the Unicode License. The memchr crate in\n"
        "it is under the MIT License, with the notice of memchr below.",
        "Crates: " + ", ".join(names),
        rust_licence("Apache-2.0"),
        rust_licence("LLVM-exception"),
        rust_licence("Unicode-3.0"),
    )


def file_section(title, pattern):
    [path] = ROOT.glob(pattern)
    return section(title, clean(path.read_text()))


def notices():
    header = (
        "Steel contains software of other projects. This file has their notices.\n"
        "`mise run licences` makes it. Do not edit it.\n"
        "\n"
        "The Flatpak also has the PCSC lite library. Its notice is in\n"
        "/app/share/licenses/me.dusansimic.Steel/pcsc-lite."
    )
    parts = [
        header,
        file_section("Steel", "LICENSE"),
        file_section("Code and knowledge from other projects", "THIRD_PARTY.md"),
        file_section(
            "srb-id-pkcs11, the PKCS#11 module for the browser",
            "vendor/srb-id-pkcs11/LICENSE",
        ),
        file_section("pcsc-z, in the module", "vendor/zig-packages/pcsc-*/LICENSE"),
        file_section("base-z, in the module", "vendor/zig-packages/base-*/LICENSE"),
        standard_library_section(),
        *crate_sections(),
    ]
    return "\n\n".join(parts) + "\n"


def main():
    text = notices()
    if sys.argv[1:] != ["--check"]:
        OUTPUT.write_text(text)
    elif not OUTPUT.exists() or OUTPUT.read_text() != text:
        sys.exit("data/licences.txt is not up to date. Run `mise run licences`.")


if __name__ == "__main__":
    main()
