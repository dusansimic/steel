#!/usr/bin/env bash
# Builds the Flatpak bundle in a container. Installs it for the user when this
# computer has flatpak.
#
# STEEL_ENGINE selects podman or docker, as for in-container.sh.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
engine=${STEEL_ENGINE:-}
if [[ -z $engine ]]; then
    engine=docker
    if command -v podman >/dev/null; then engine=podman; fi
fi

# flatpak-builder makes its own sandbox, which needs a privileged container. All
# worktrees share the downloaded SDK extensions. flatpak locks them.
"$engine" run --rm --init --privileged --security-opt label=disable \
    --volume "$root:$root" --workdir "$root" \
    --volume steel-flatpak:/var/lib/steel-flatpak \
    --env FLATPAK_USER_DIR=/var/lib/steel-flatpak \
    --env CARGO_BUILD_JOBS \
    ghcr.io/flathub-infra/flatpak-github-actions:gnome-51 \
    build-aux/flatpak/build.sh

bundle=$root/target/flatpak/steel-$(uname -m).flatpak
if command -v flatpak >/dev/null; then
    flatpak install --user --reinstall --assumeyes "$bundle"
else
    echo "Bundle: $bundle"
    echo "Install it with: flatpak install --user $bundle"
fi
