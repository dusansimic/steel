#!/bin/sh
# Prints the tag of the development image: a hash of the files that go into it.
# The laptop and CI use this script, so they find the same image.
set -eu
cd "$(dirname "$0")/.."
hashes=$(sha256sum build-aux/Containerfile build-aux/Containerfile.dockerignore mise.toml mise.lock)
printf '%s\n' "$hashes" | sha256sum | cut -c1-16
