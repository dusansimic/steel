#!/usr/bin/env bash
# Runs a command in the development container. Inside the container it runs the
# command directly.
#
#   in-container.sh --setup             get or build the image
#   in-container.sh COMMAND...          run COMMAND in the repository
#   in-container.sh --display COMMAND...  also give it the display of the user
#
# STEEL_ENGINE selects podman or docker. The default is podman, if it exists.
set -euo pipefail

display=
if [[ ${1:-} == --display ]]; then
    display=1
    shift
fi

if [[ ${STEEL_IN_CONTAINER:-} == 1 ]]; then
    [[ $1 == --setup ]] && exit 0
    exec "$@"
fi

root=$(cd "$(dirname "$0")/.." && pwd)
tag=$("$root/build-aux/image-tag.sh")
image=localhost/steel-dev:$tag
published=ghcr.io/dusansimic/steel-dev:$tag

engine=${STEEL_ENGINE:-}
if [[ -z $engine ]]; then
    engine=docker
    if command -v podman >/dev/null; then engine=podman; fi
fi

pull() {
    "$engine" pull "$published" && "$engine" tag "$published" "$image"
}

build() {
    local args=(build --file "$root/build-aux/Containerfile" --tag "$image")
    # Docker finds the ignore file by its name. Podman does not.
    if [[ $("$engine" --version) == podman* ]]; then
        args+=(--ignorefile "$root/build-aux/Containerfile.dockerignore")
    fi
    # A token prevents the GitHub rate limit while mise downloads the tools.
    if [[ -n ${GITHUB_TOKEN:-} ]]; then
        args+=(--secret "id=github_token,env=GITHUB_TOKEN")
    fi
    "$engine" "${args[@]}" "$root"
}

have_image() {
    "$engine" image inspect "$image" >/dev/null 2>&1
}

if [[ $1 == --setup ]]; then
    # The published image gets new system packages each week, so try it first.
    pull || have_image || build
    exit 0
fi

have_image || pull || build

run=(run --rm --init
    # No relabel of the files of the user on SELinux systems.
    --security-opt label=disable
    # The same path as on the host, so that error messages point to real files.
    --volume "$root:$root"
    --workdir "$root"
    # All worktrees share the downloaded crates. Cargo locks them.
    --volume steel-cargo:/opt/cargo/registry
    --env HOME=/tmp
    --env "CARGO_TARGET_DIR=$root/target/container"
    --env "MISE_TRUSTED_CONFIG_PATHS=$root")

# With rootless podman or docker, root in the container is the user on the host.
# A docker daemon that runs as root needs the user ID, or root owns new files.
if [[ $("$engine" --version) != podman* ]] &&
    [[ $("$engine" info --format '{{.SecurityOptions}}') != *rootless* ]]; then
    run+=(--user "$(id -u):$(id -g)")
fi

if [[ -t 0 && -t 1 ]]; then
    run+=(--interactive --tty)
fi

for name in CARGO_BUILD_JOBS NEXTEST_TEST_THREADS; do
    if [[ -n ${!name:-} ]]; then run+=(--env "$name"); fi
done

if [[ $display ]]; then
    run+=(--env XDG_RUNTIME_DIR=/tmp)
    if [[ -n ${WAYLAND_DISPLAY:-} ]]; then
        socket=$WAYLAND_DISPLAY
        [[ $socket == /* ]] || socket=$XDG_RUNTIME_DIR/$socket
        run+=(--volume "$socket:/tmp/wayland-0" --env WAYLAND_DISPLAY=wayland-0)
    elif [[ -n ${DISPLAY:-} ]]; then
        run+=(--volume /tmp/.X11-unix:/tmp/.X11-unix --env DISPLAY)
        if [[ -n ${XAUTHORITY:-} ]]; then
            run+=(--volume "$XAUTHORITY:/tmp/xauthority:ro" --env XAUTHORITY=/tmp/xauthority)
        fi
    else
        echo "in-container.sh: there is no Wayland or X11 display" >&2
        exit 1
    fi
    # The session bus gives the light or dark style and the accent colour.
    if [[ -S ${XDG_RUNTIME_DIR:-}/bus ]]; then
        run+=(--volume "$XDG_RUNTIME_DIR/bus:/tmp/bus"
            --env DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/bus)
    fi
    # The session bus gives this path to screen readers, so keep it.
    if [[ -d ${XDG_RUNTIME_DIR:-}/at-spi ]]; then
        run+=(--volume "$XDG_RUNTIME_DIR/at-spi:$XDG_RUNTIME_DIR/at-spi")
    fi
    if [[ -e /dev/dri ]]; then run+=(--device /dev/dri); fi
    # The session bus accepts only the user ID of the user. Docker has it from
    # `--user` above.
    if [[ $("$engine" --version) == podman* ]]; then run+=(--userns=keep-id); fi
fi

exec "$engine" "${run[@]}" "$image" mise exec -- "$@"
