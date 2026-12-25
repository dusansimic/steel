#!/usr/bin/env bash
# All static checks. Runs in the development container.
set -euo pipefail
shopt -s nullglob globstar

cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo deny check
shellcheck build-aux/*.sh
# Without a .git directory, actionlint does not find its configuration.
actionlint -config-file .github/actionlint.yaml .github/workflows/*.yml
zizmor --offline .github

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

for file in po/*.po; do
    msgfmt --check --output-file=/dev/null "$file"
done
