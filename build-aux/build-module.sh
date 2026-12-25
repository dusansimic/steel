#!/usr/bin/env bash
# Builds the PKCS#11 module for the browser from the sources in vendor/ and the
# patches in vendor/patches/, without network. Runs in the development container.
#
#   build-module.sh [ARCH...]    x86_64 and aarch64 by default
#
# The result is target/module/ARCH/libsrb-id-pkcs11.so.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out=$root/target/module
# The browser of the host loads the module, so it must run on older systems.
glibc=2.28

arches=("$@")
((${#arches[@]})) || arches=(x86_64 aarch64)

# Two tasks can build at the same time, for example test:e2e and test:stack.
mkdir -p "$out"
exec 9>"$out/lock"
flock 9

export ZIG_GLOBAL_CACHE_DIR=$out/cache/global
# pkg-config gives the paths of this system, which are wrong for another target.
export PKG_CONFIG=false

jobs=()
[[ -z ${CARGO_BUILD_JOBS:-} ]] || jobs=("-j$CARGO_BUILD_JOBS")

# The strip program of the Rust toolchain knows both processor types.
strip=$(find "$(rustc --print sysroot)/lib/rustlib" -name llvm-strip)

# A package directory has the name from build.zig.zon, but not each directory has
# all the files of the package. So the list gives the hash of the files here.
(cd "$root/vendor/zig-packages" &&
    for package in *; do echo "$package $(zig fetch "$package")"; done) |
    diff "$root/vendor/zig-packages.hashes" - || {
    echo "vendor/zig-packages/ is not as in vendor/zig-packages.hashes" >&2
    exit 1
}

for arch in "${arches[@]}"; do
    target=$arch-linux-gnu.$glibc
    work=$out/work/$arch
    module=$out/$arch/libsrb-id-pkcs11.so
    rm -rf "$work"
    mkdir -p "$work/stub/lib" "$out/$arch"

    # The patches are for a copy, so that vendor/ stays as upstream. git takes
    # the copy for a part of this repository and then skips the patches. The
    # ceiling stops that.
    cp -R "$root/vendor/srb-id-pkcs11" "$work/source"
    for patch in "$root"/vendor/patches/*.patch; do
        GIT_CEILING_DIRECTORIES=$work git -C "$work/source" apply "$patch"
    done

    # The link needs only the name and the symbols of libpcsclite, so a stub is
    # enough. The module uses the library of the system when it runs.
    for name in BeginTransaction Cancel Connect Control Disconnect \
        EndTransaction EstablishContext FreeMemory GetAttrib GetStatusChange \
        IsValidContext ListReaderGroups ListReaders Reconnect ReleaseContext \
        SetAttrib Status Transmit; do
        echo "void SCard$name(void) {}"
    done >"$work/stub/pcsclite.c"
    zig cc -target "$target" -shared -fPIC -Wl,-soname,libpcsclite.so.1 \
        -o "$work/stub/lib/libpcsclite.so" "$work/stub/pcsclite.c"

    (cd "$work/source" &&
        zig build "${jobs[@]}" --system "$root/vendor/zig-packages" \
            --search-prefix "$work/stub" --cache-dir "$out/cache/local" \
            --prefix "$work" -Dtarget="$target" -Doptimize=ReleaseSafe)

    # The debug data contains the paths of this computer.
    "$strip" --strip-all -o "$work/libsrb-id-pkcs11.so" "$work/lib/libsrb-id-pkcs11.so"
    "$root/build-aux/check-module.sh" "$work/libsrb-id-pkcs11.so" "$glibc"
    # In one step: a test can have the old file loaded.
    mv "$work/libsrb-id-pkcs11.so" "$module"
done
