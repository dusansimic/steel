#!/usr/bin/env bash
# Builds the Flatpak bundle in target/flatpak/. Runs in the GNOME builder image,
# see run.sh.
set -euo pipefail

cd "$(dirname "$0")/../.."
out=target/flatpak
arch=$(flatpak --default-arch)
flathub=https://dl.flathub.org/repo/flathub.flatpakrepo
jobs=${CARGO_BUILD_JOBS:-$(nproc)}

# The image has the runtime and the SDK, but not the SDK extensions of the
# manifest. Their branch is that of the freedesktop SDK under GNOME 51.
flatpak remote-add --user --if-not-exists flathub "$flathub"
flatpak install --user --or-update --noninteractive flathub \
    org.freedesktop.Sdk.Extension.rust-stable//26.08 \
    org.freedesktop.Sdk.Extension.llvm22//26.08

# The builder image has no FUSE, so without rofiles-fuse.
nice flatpak-builder --user --disable-rofiles-fuse \
    --force-clean --jobs="$jobs" \
    --state-dir="$out/state" --repo="$out/repo" \
    "$out/build" build-aux/me.dusansimic.Steel.yaml
# With the address of the runtime, so that an installation can get it.
flatpak build-bundle --runtime-repo="$flathub" \
    "$out/repo" "$out/steel-$arch.flatpak" me.dusansimic.Steel
