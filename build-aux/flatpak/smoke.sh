#!/usr/bin/env bash
# Tests the bundle of run.sh: installs it on an Ubuntu 26.04 system in a
# container and reads a virtual card with it. The container has its own pcscd,
# so the test does not touch the card service of this computer.
#
# STEEL_ENGINE selects podman or docker, as for in-container.sh.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
engine=${STEEL_ENGINE:-}
if [[ -z $engine ]]; then
    engine=docker
    if command -v podman >/dev/null; then engine=podman; fi
fi
image=localhost/steel-flatpak-test

"$engine" build --tag "$image" \
    --file "$root/build-aux/flatpak/smoke.Containerfile" "$root/build-aux/flatpak"
# Flatpak makes its own sandbox, which needs a privileged container. All
# worktrees share the GNOME runtime and the crates. The app is installed for the
# user of the container, so each run has its own.
"$engine" run --rm --init --privileged --security-opt label=disable \
    --volume "$root:$root" --workdir "$root" \
    --volume steel-flatpak-test:/var/lib/flatpak \
    --volume steel-flatpak-test-cargo:/root/.cargo \
    --env CARGO_BUILD_JOBS \
    "$image" build-aux/flatpak/smoke-test.sh
