#!/bin/sh
# Builds the program for Meson.
#
#   cargo-build.sh SOURCE-DIRECTORY TARGET-DIRECTORY PROFILE OUTPUT
set -eu
source=$1
target=$2
profile=$3
output=$4

# flatpak-builder gives the limit of its --jobs option here.
[ -z "${FLATPAK_BUILDER_N_JOBS:-}" ] || export CARGO_BUILD_JOBS="$FLATPAK_BUILDER_N_JOBS"

cargo build --manifest-path "$source/Cargo.toml" --target-dir "$target" \
    --locked --package steel --profile "$profile"
[ "$profile" = dev ] && profile=debug
cp "$target/$profile/steel" "$output"
