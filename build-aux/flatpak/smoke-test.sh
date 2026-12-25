#!/usr/bin/env bash
# The test in the container of smoke.sh. It runs as root. Logs and screenshots
# go to test-output/flatpak/.
set -euo pipefail

cd "$(dirname "$0")/../.."
bundle=target/flatpak/steel-$(uname -m).flatpak
if [[ ! -f $bundle ]]; then
    echo "smoke-test.sh: there is no $bundle. Run 'mise run flatpak' first." >&2
    exit 1
fi

# The virtual card needs the Rust version of mise.toml. Ubuntu has an older one.
rust=$(sed -n 's/^rust = { version = "\([^"]*\)".*/\1/p' mise.toml)
export RUSTUP_HOME=/root/.cargo/rustup
rustup toolchain install "$rust" --profile minimal
export CARGO_TARGET_DIR=$PWD/target/flatpak-test
nice cargo "+$rust" build --locked -p steel-virtual-card --bin steel-vcard

# A home that a user who is not root can read: that user tests the browser
# support. Flatpak installs the app into it.
HOME=$(mktemp -d)
export HOME
chmod 755 "$HOME"
export FLATPAK_USER_DIR=$HOME/.local/share/flatpak

flatpak remote-add --system --if-not-exists flathub \
    https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --system --or-update --noninteractive flathub org.gnome.Platform//51
flatpak install --user --noninteractive --bundle "$bundle"

# The notices of all software in the bundle.
licences=$FLATPAK_USER_DIR/app/me.dusansimic.Steel/current/active/files/share/licenses/me.dusansimic.Steel
for file in LICENSE THIRD_PARTY.md licences.txt pcsc-lite/COPYING; do
    if [[ ! -s $licences/$file ]]; then
        echo "smoke-test.sh: the bundle has no $file." >&2
        find "$licences" >&2
        exit 1
    fi
done

export STEEL_E2E_OUTPUT=$PWD/test-output/flatpak
export STEEL_VCARD_BIN=$CARGO_TARGET_DIR/debug/steel-vcard
rm -rf "$STEEL_E2E_OUTPUT"
mkdir -p "$STEEL_E2E_OUTPUT"

XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR

# Runs the tests of the installed app that the filter selects.
smoke() {
    env LANG=C.UTF-8 GDK_BACKEND=x11 \
        dbus-run-session -- \
        xvfb-run -a -s "-screen 0 480x720x24" \
        python3 -m pytest -p no:cacheprovider --assert=plain -v tests/e2e/flatpak_smoke.py -k "$1"
}

# Without the card service: the sandbox has no socket then.
smoke without_card_service

# The pcscd and the virtual reader of Ubuntu.
pcscd --foreground --disable-polkit >"$STEEL_E2E_OUTPUT/pcscd.log" 2>&1 &
trap 'kill %1' EXIT
smoke "not without_card_service"
