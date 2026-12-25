#!/usr/bin/env bash
# Interface tests in a virtual X server, one run for each language. Screenshots
# go to test-output/screenshots/, sample PDF files to test-output/pdf/. Runs in the development container. An argument
# selects the tests with this text in their name.
set -euo pipefail

export STEEL_SCREENSHOTS=$PWD/test-output/screenshots
export STEEL_PDF=$PWD/test-output/pdf
rm -rf "$STEEL_SCREENSHOTS" "$STEEL_PDF"

cargo test --locked -p steel --features demo --test gui --no-run

# An empty home, so that no setting of the computer changes a result.
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT

# The browser of the tests only writes down each address that Steel opens. So no
# test reaches a portal.
export STEEL_TEST_OPENED=$home/opened
mkdir -p "$home/.local/share/applications" "$home/config"
# shellcheck disable=SC2016 # The script expands $1 when it runs.
printf '#!/bin/sh\necho "$1" >>"%s"\n' "$STEEL_TEST_OPENED" >"$home/browser"
chmod +x "$home/browser"
printf '[Desktop Entry]\nType=Application\nName=Test Browser\nExec=%s %%u\n' "$home/browser" \
    >"$home/.local/share/applications/steel-test-browser.desktop"
printf '[Default Applications]\nx-scheme-handler/https=steel-test-browser.desktop\n' \
    >"$home/config/mimeapps.list"

for locale in en=en_US.UTF-8 sr=sr_RS.UTF-8 sr@latin=sr_RS.UTF-8@latin; do
    env \
        HOME="$home" XDG_STATE_HOME="$home/state" XDG_CONFIG_HOME="$home/config" \
        CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
        LANG="${locale#*=}" LANGUAGE="${locale%%=*}" \
        GDK_BACKEND=x11 GSK_RENDERER=cairo ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals \
        dbus-run-session -- \
        xvfb-run -a -s "-screen 0 1280x1800x24" \
        cargo test --locked -p steel --features demo --test gui -- "$@"
done
