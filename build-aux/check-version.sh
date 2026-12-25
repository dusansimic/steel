#!/usr/bin/env bash
# Checks that Cargo.toml, meson.build and the metainfo have the same version.
# With the tag of a release as the argument, the tag must have it too.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
meson=$(sed -n "s/^  version: '\(.*\)',$/\1/p" meson.build)
# The first release in the list is the newest one.
metainfo=$(python3 -c '
import sys
from xml.etree import ElementTree

print(ElementTree.parse(sys.argv[1]).find("releases/release").get("version"))
' data/me.dusansimic.Steel.metainfo.xml.in)

fail() {
    echo "check-version.sh: $1" >&2
    exit 1
}
[[ -n $cargo ]] || fail "Cargo.toml has no version"
[[ $meson == "$cargo" ]] || fail "meson.build has '$meson', Cargo.toml has '$cargo'"
[[ $metainfo == "$cargo" ]] || fail "the metainfo has '$metainfo', Cargo.toml has '$cargo'"
[[ $# == 0 || $1 == "v$cargo" ]] || fail "the tag is '$1', the version is '$cargo'"
