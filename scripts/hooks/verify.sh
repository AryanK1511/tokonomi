#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

echo "==> cargo fmt --check"
cargo fmt --all -- --check

echo "==> cargo clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> tests"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
test_home=$(mktemp -d)
trap 'rm -rf -- "$test_home"' EXIT
export HOME="$test_home"
if command -v cargo-nextest >/dev/null 2>&1; then
  cargo nextest run --workspace --no-tests=pass
else
  echo "note: cargo-nextest not found, falling back to cargo test" >&2
  cargo test --workspace
fi

echo "==> check-spec-links"
scripts/hooks/check-spec-links.sh

echo "verify: PASS"
