#!/usr/bin/env bash
set -euo pipefail

input="$(cat)"

term_reason="$(printf '%s' "$input" | jq -r '.terminationReason // ""' 2>/dev/null || true)"
cont_active="$(printf '%s' "$input" | jq -r '.continuationActive // false' 2>/dev/null || echo false)"

# Only gate normal turn completions, and never loop after a continuation turn.
if [[ "$term_reason" != "NO_TOOL_CALL" || "$cont_active" == "true" ]]; then
  echo '{}'
  exit 0
fi

# Honor TESTS-DISPUTED escape hatch if present in the latest transcript entry.
transcript_path="$(printf '%s' "$input" | jq -r '.transcriptPath // ""' 2>/dev/null || true)"
if [[ -n "$transcript_path" && -r "$transcript_path" ]]; then
  if tail -n 5 "$transcript_path" 2>/dev/null | grep -q 'TESTS-DISPUTED'; then
    echo '{}'
    exit 0
  fi
fi

cwd="$(printf '%s' "$input" | jq -r '.cwd // ""' 2>/dev/null || true)"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
if [[ -n "$cwd" && -d "$cwd" ]]; then
  cd "$cwd"
else
  cd "$repo_root"
fi

# Skip verification on pure Q&A / docs turns where no code, spec, or gate files changed.
dirty="$(git status --porcelain -- Cargo.toml Cargo.lock crates SPEC.md spec scripts/hooks 2>/dev/null || true)"
if [[ -z "$dirty" ]]; then
  echo '{}'
  exit 0
fi

output=""
if ! output="$("$repo_root/scripts/hooks/verify.sh" 2>&1)"; then
  summary="$(printf '%s\n' "$output" | tail -n 80)"
  reason="$(printf 'Verification gate failed (fix issues or halt with TESTS-DISPUTED: <REQ-ID> <reason>):\n%s' "$summary")"
  jq -nc --arg reason "$reason" '{decision: "continue", reason: $reason}'
  exit 0
fi

echo '{}'
exit 0
