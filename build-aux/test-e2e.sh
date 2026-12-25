#!/usr/bin/env bash
# End to end tests: the real program, pcscd, the virtual reader and the virtual
# card. Logs and screenshots go to test-output/e2e/. Runs as root in the
# development container. Arguments go to pytest.
set -euo pipefail

# The release program: without the demo feature.
cargo build --locked -p steel
cargo build --locked -p steel-virtual-card --bin steel-vcard

target=${CARGO_TARGET_DIR:-$PWD/target}
export STEEL_BIN=$target/debug/steel
export STEEL_VCARD_BIN=$target/debug/steel-vcard
export STEEL_E2E_OUTPUT=$PWD/test-output/e2e
rm -rf "$STEEL_E2E_OUTPUT"
mkdir -p "$STEEL_E2E_OUTPUT"

env LANG=en_US.UTF-8 LANGUAGE=en \
    GDK_BACKEND=x11 GSK_RENDERER=cairo ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals \
    dbus-run-session -- \
    xvfb-run -a -s "-screen 0 480x720x24" \
    /opt/playwright/bin/python -m pytest -p no:cacheprovider --assert=plain -v tests/e2e "$@"
