#!/usr/bin/env bash
# Starts the program with a virtual card. Runs in the development container.
# The first argument is the scenario, see `steel --demo=help`.
set -euo pipefail

exec cargo run --locked -p steel --features demo -- "--demo=${1:-normal}"
