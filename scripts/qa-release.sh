#!/bin/sh
# Shared by pull requests and the release job, before any signing credentials.
set -eu
cd "$(dirname "$0")/.."
export CARGO_BUILD_TARGET=aarch64-apple-darwin

cargo fmt --check
sh scripts/test-cost.sh
cargo test --locked
sh scripts/qa-ui.sh
sh scripts/qa-visual.sh
sh scripts/qa-performance.sh
cargo clippy --locked --all-targets -- -D warnings
