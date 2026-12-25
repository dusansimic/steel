#!/usr/bin/env bash
# End to end tests: the real program, pcscd, the virtual reader and the virtual
# card. Logs and screenshots go to test-output/e2e/. Runs as root in the
# development container. Arguments go to pytest.
set -euo pipefail

# The module of the browser support, for E9.
arch=$(uname -m)
build-aux/build-module.sh "$arch"
# The release program: without the demo feature.
cargo build --locked -p steel
cargo build --locked -p steel-virtual-card --bin steel-vcard

target=${CARGO_TARGET_DIR:-$PWD/target}
export STEEL_BIN=$target/debug/steel
export STEEL_VCARD_BIN=$target/debug/steel-vcard
export STEEL_E2E_OUTPUT=$PWD/test-output/e2e
rm -rf "$STEEL_E2E_OUTPUT"
mkdir -p "$STEEL_E2E_OUTPUT"
export LANG=en_US.UTF-8 LANGUAGE=en \
    GDK_BACKEND=x11 GSK_RENDERER=cairo ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals

# Runs pytest in a session with a virtual X server: SCREEN ARGUMENTS...
# shellcheck disable=SC2329 # E9 calls it through `bash -c`.
session() {
    local screen=$1
    shift
    dbus-run-session -- xvfb-run -a -s "-screen 0 $screen" \
        /opt/playwright/bin/python -B -m pytest -p no:cacheprovider --assert=plain -v "$@"
}

# A filter in the arguments, as `-k e9`, can leave one of the two runs without a
# test, but not both. pytest then ends with the status 5.
status=0
empty=0
run() {
    local code=0
    "$@" || code=$?
    case $code in
        0) ;;
        5) empty=$((empty + 1)) ;;
        *) status=1 ;;
    esac
}

run session 480x720x24 tests/e2e "$@"

# E9: p11-kit ignores the module files of root, so this scenario runs as the
# user nobody, with a copy of the files that this user can read.
e9=$(mktemp -d)
pcscd=
# shellcheck disable=SC2329 # The trap calls it.
cleanup() {
    [[ -z $pcscd ]] || kill "$pcscd" || true
    cp -R "$e9/output/." "$STEEL_E2E_OUTPUT"
    rm -rf "$e9"
}
trap cleanup EXIT
mkdir "$e9/output" "$e9/home"
cp -R tests/e2e "$e9/tests"
cp "$STEEL_BIN" "$STEEL_VCARD_BIN" "target/module/$arch/libsrb-id-pkcs11.so" "$e9/"
chmod -R a+rX "$e9"
chown nobody "$e9/output" "$e9/home"
pcscd --foreground --disable-polkit >"$STEEL_E2E_OUTPUT/pcscd-e9.log" 2>&1 &
pcscd=$!
export -f session
run env -C "$e9" \
    HOME="$e9/home" STEEL_BIN="$e9/steel" STEEL_VCARD_BIN="$e9/steel-vcard" \
    STEEL_MODULE_SOURCE="$e9/libsrb-id-pkcs11.so" STEEL_E2E_OUTPUT="$e9/output" \
    setpriv --reuid=nobody --regid=nobody --clear-groups \
    bash -c 'session "$@"' session 1000x800x24 tests/e9_euprava.py "$@"

# Without a filter, each run must have a test.
if ((empty > ($# ? 1 : 0))); then
    echo "A run found no test." >&2
    status=1
fi
exit "$status"
