#!/usr/bin/env bash
set -euo pipefail

input="$(cat)"

stop_active="$(printf '%s' "$input" | jq -r '.stop_hook_active // false' 2>/dev/null || echo false)"
if [[ "$stop_active" == "true" ]]; then
  exit 0
fi

last_msg="$(printf '%s' "$input" | jq -r '.last_assistant_message // ""' 2>/dev/null || true)"
if [[ "$last_msg" == *"TESTS-DISPUTED"* ]]; then
  exit 0
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

# Skip verification on pure Q&A / docs turns where no code, spec, or gate files changed.
dirty="$(git status --porcelain -- Cargo.toml Cargo.lock crates SPEC.md spec scripts/hooks 2>/dev/null || true)"
if [[ -z "$dirty" ]]; then
  exit 0
fi

output=""
if ! output="$("$repo_root/scripts/hooks/verify.sh" 2>&1)"; then
  echo "Verification gate failed (fix issues or halt with TESTS-DISPUTED: <REQ-ID> <reason>):" >&2
  printf '%s\n' "$output" | tail -n 80 >&2
  exit 2
fi

exit 0
