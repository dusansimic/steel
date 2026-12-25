#!/usr/bin/env bash
# All static checks. Runs in the development container.
set -euo pipefail
shopt -s nullglob globstar

cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
# The demo feature and the interface tests, which `cargo test` does not build.
cargo clippy -p steel --features demo --all-targets --locked -- -D warnings
# `--all-targets` leaves out a test with `test = false`, so this one is named.
cargo clippy -p steel --features demo --test gui --locked -- -D warnings
# A release has no demo mode and no virtual card.
dependencies=$(cargo tree --locked -p steel -e normal)
if [[ $dependencies == *steel-virtual-card* ]]; then
    echo "lint: the release build of steel contains the virtual card" >&2
    exit 1
fi
cargo deny check
shellcheck build-aux/*.sh build-aux/*/*.sh
# Without a .git directory, actionlint does not find its configuration.
actionlint -config-file .github/actionlint.yaml .github/workflows/*.yml
zizmor --offline .github
ruff format --no-cache --check tests build-aux
ruff check --no-cache tests build-aux
build-aux/flatpak/cargo-sources.py --check
build-aux/licences.py --check

blueprints=(app/**/*.blp data/**/*.blp)
if ((${#blueprints[@]})); then
    blueprint-compiler format "${blueprints[@]}"
fi

for file in data/*.metainfo.xml data/*.metainfo.xml.in; do
    appstreamcli validate --no-net "$file"
done

for file in data/*.desktop data/*.desktop.in; do
    # The validator accepts only the .desktop suffix.
    copy=$(mktemp --suffix=.desktop)
    cp "$file" "$copy"
    desktop-file-validate "$copy"
    rm "$copy"
done

# Each file with text for the user is in POTFILES.
diff <(grep -rlE '\bn?gettext\(|_\("' app/src app/ui | sort) <(grep '^app/' po/POTFILES | sort)

# Each text has a translation in each language.
template=$(mktemp)
if ! messages=$(xgettext --from-code=UTF-8 --keyword=_ --keyword=gettext --keyword=ngettext:1,2 \
    --files-from=po/POTFILES --output="$template" 2>&1); then
    echo "$messages" >&2
    exit 1
fi
for file in po/*.po; do
    msgfmt --check --output-file=/dev/null "$file"
    msgcmp "$file" "$template"
done
rm "$template"

# Serbian Latin is Serbian Cyrillic, letter for letter. After a change of
# sr.po, `msgfilter recode-sr-latin` gives the text for sr@latin.po.
entries() {
    msgattrib --no-location --sort-output --no-wrap "$@" | sed '1,/^$/d; /^#/d'
}
if ! diff <(LC_ALL=C.UTF-8 msgfilter --keep-header -i po/sr.po recode-sr-latin | entries) \
    <(entries po/sr@latin.po); then
    echo "lint: sr@latin.po is not the Latin form of sr.po" >&2
    exit 1
fi

# The version of the crates is the version of the installation.
build-aux/check-version.sh
