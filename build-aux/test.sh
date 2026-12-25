#!/usr/bin/env bash
# Unit and integration tests with a coverage report. Runs in the development
# container. Arguments go to cargo-nextest.
set -euo pipefail

report=test-output/coverage
mkdir -p "$report"

cargo llvm-cov nextest --workspace --locked --lcov --output-path "$report/lcov.info" "$@"
# nextest does not run documentation tests.
cargo test --workspace --locked --doc
cargo llvm-cov report --html --output-dir "$report"
cargo llvm-cov report --summary-only
