#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../../website"

: "${VERCEL_TOKEN:?Missing environment secret VERCEL_TOKEN}"
: "${VERCEL_ORG_ID:?Missing environment secret VERCEL_ORG_ID}"
: "${VERCEL_PROJECT_ID:?Missing environment secret VERCEL_PROJECT_ID}"

vercel_cli() {
  pnpm dlx vercel@69.2.0 "$@"
}

case "$GITHUB_EVENT_NAME:$GITHUB_REF" in
  pull_request:refs/pull/*/merge)
    vercel_cli pull --yes --environment=preview --git-branch="$GITHUB_HEAD_REF"
    vercel_cli build
    url=$(vercel_cli deploy --prebuilt --meta githubDeployment=1 --meta "githubCommitRef=$GITHUB_HEAD_REF")
    ;;
  push:refs/heads/main|workflow_dispatch:refs/heads/main)
    vercel_cli pull --yes --environment=production
    vercel_cli build --prod
    url=$(vercel_cli deploy --prebuilt --prod)
    ;;
  *)
    echo "Unexpected deployment event or ref" >&2
    exit 1
    ;;
esac

if [[ ! "$url" =~ ^https://[a-zA-Z0-9.-]+/?$ ]]; then
  echo "Expected one HTTPS deployment URL from the Vercel CLI" >&2
  exit 1
fi
echo "url=$url" >> "$GITHUB_OUTPUT"
echo "Website deployment: $url" >> "$GITHUB_STEP_SUMMARY"
