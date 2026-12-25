#!/usr/bin/env bash
# The stack test: pcscd, the virtual reader, the virtual card, the PKCS#11
# module, p11-kit and NSS. Runs as root in the development container, where no
# other pcscd runs. Logs go to test-output/stack/.
set -euo pipefail

if [[ ${STEEL_IN_CONTAINER:-} != 1 || $(id -u) != 0 ]]; then
    echo "test-stack.sh: needs root in the development container" >&2
    exit 1
fi

arch=$(uname -m)
build-aux/build-module.sh "$arch"
cargo build --locked -p steel-virtual-card --bin steel-vcard
cargo test --locked -p steel-virtual-card --test pcscd --no-run

target=${CARGO_TARGET_DIR:-$PWD/target}
export STEEL_VCARD_BIN=$target/debug/steel-vcard
export STEEL_MODULE=$PWD/target/module/$arch/libsrb-id-pkcs11.so
export STEEL_STACK_OUTPUT=$PWD/test-output/stack
rm -rf "$STEEL_STACK_OUTPUT"
mkdir -p "$STEEL_STACK_OUTPUT"

# This test starts and stops its own pcscd, so it runs first.
log=$STEEL_STACK_OUTPUT/pcscd-test.log
if ! timeout --kill-after=10 120 \
    cargo test --locked -p steel-virtual-card --test pcscd -- --ignored >"$log" 2>&1; then
    echo "stack: the pcscd test of steel-virtual-card failed, see $log" >&2
    exit 1
fi
echo "ok  the pcscd test of steel-virtual-card"

timeout --kill-after=10 240 python3 -B tests/stack/stack.py
