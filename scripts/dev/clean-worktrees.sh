#!/usr/bin/env bash
set -euo pipefail

if (( $# != 0 )); then
  printf 'Usage: %s\n' "${0##*/}" >&2
  exit 2
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
exec 3<&0

git -C "$repo_root" worktree list --porcelain -z | {
  main=true
  failed=0
  candidates=()
  while IFS= read -r -d '' field; do
    case "$field" in
      'worktree '*)
        worktree="${field#worktree }"
        head=
        detached=false
        locked=false
        ;;
      'HEAD '*) head="${field#HEAD }" ;;
      detached) detached=true ;;
      locked|'locked '*) locked=true ;;
      '')
        if "$main"; then
          main=false
          continue
        fi

        if "$locked"; then
          printf 'Skipped locked worktree %q\n' "$worktree" >&2
          failed=1
          continue
        fi

        if "$detached"; then
          refs="$(git -C "$repo_root" for-each-ref --count=1 --contains "$head" refs/heads refs/tags)"
          if [[ -z "$refs" ]]; then
            printf 'Skipped detached worktree %q with an unreferenced commit\n' "$worktree" >&2
            failed=1
            continue
          fi
        fi

        candidates+=("$worktree")
        ;;
    esac
  done

  if [[ -z "${candidates[0]-}" ]]; then
    printf 'No linked worktrees to remove.\n'
    exit "$failed"
  fi

  printf 'Linked Git worktrees:\n'
  printf '  %q\n' "${candidates[@]}"
  printf 'Git will keep dirty worktrees. Ignored files can be deleted.\n'
  printf 'Remove these worktrees? [y/N] '
  if ! IFS= read -r answer <&3; then
    printf '\n'
    answer=
  fi

  case "$answer" in
    [Yy]|[Yy][Ee][Ss]) ;;
    *) printf 'Cleanup canceled.\n'; exit 0 ;;
  esac

  for worktree in "${candidates[@]}"; do
    if git -C "$repo_root" worktree remove -- "$worktree"; then
      printf 'Removed %q\n' "$worktree"
    else
      printf 'Could not remove %q\n' "$worktree" >&2
      failed=1
    fi
  done
  exit "$failed"
}
