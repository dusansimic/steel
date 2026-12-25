#!/usr/bin/env bash
# Checks that a browser of the host can load the PKCS#11 module: it needs only
# glibc and libpcsclite, and no glibc newer than the limit.
#
#   check-module.sh FILE GLIBC
set -euo pipefail

file=$1
limit=$2

fail() {
    echo "$file: $1" >&2
    exit 1
}

dynamic=$(readelf --dynamic --wide "$file")
symbols=$(readelf --dyn-syms --wide "$file")
versions=$(readelf --version-info --wide "$file")

needed=$(sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' <<<"$dynamic")
while read -r library; do
    case $library in
    # libpthread and ld-linux are parts of glibc.
    libc.so.6 | libpthread.so.0 | ld-linux-*.so.* | libpcsclite.so.1) ;;
    *) fail "needs $library" ;;
    esac
done <<<"$needed"
grep -qx libpcsclite.so.1 <<<"$needed" || fail "does not need libpcsclite.so.1"
! grep -Eq '\((RPATH|RUNPATH)\)' <<<"$dynamic" || fail "has a library search path"

highest=$(grep -o 'GLIBC_[0-9][0-9.]*' <<<"$versions" | sed 's/GLIBC_//' | sort -V | tail -n 1)
[[ $(printf '%s\n' "$highest" "$limit" | sort -V | tail -n 1) == "$limit" ]] ||
    fail "needs glibc $highest, the limit is $limit"

# The columns of readelf: number, value, size, type, binding, visibility,
# section and name. An undefined symbol has the section UND.
awk '$4 == "FUNC" && $5 == "GLOBAL" && $7 != "UND" && $8 == "C_GetFunctionList" { found = 1 }
    END { exit !found }' <<<"$symbols" || fail "does not export C_GetFunctionList"

echo "$file: needs glibc $highest and ${needed//$'\n'/, }"
