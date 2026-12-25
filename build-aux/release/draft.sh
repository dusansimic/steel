#!/usr/bin/env bash
# Makes a draft release on GitHub from the bundles. Runs in release.yml with
# GH_TOKEN.
#
#   draft.sh TAG DIRECTORY
set -euo pipefail

tag=$1
cd "$2"
# A release has both processor types, or it does not exist.
bundles=(steel-x86_64.flatpak steel-aarch64.flatpak)
sha256sum "${bundles[@]}" >SHA256SUMS

notes="## Install

Download the file for your processor. Then run, for example:

\`\`\`sh
flatpak install --user steel-x86_64.flatpak
\`\`\`

## Check the download

\`\`\`sh
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify steel-x86_64.flatpak --repo $GITHUB_REPOSITORY
\`\`\`
"

gh release create "$tag" --draft --verify-tag --title "Steel ${tag#v}" \
    --notes "$notes" --generate-notes "${bundles[@]}" SHA256SUMS
