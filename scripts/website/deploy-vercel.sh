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
    deployment=$(vercel_cli deploy --prebuilt --json --meta githubDeployment=1 --meta "githubCommitRef=$GITHUB_HEAD_REF")
    ;;
  push:refs/heads/main|workflow_dispatch:refs/heads/main)
    vercel_cli pull --yes --environment=production
    vercel_cli build --prod
    deployment=$(vercel_cli deploy --prebuilt --json --prod)
    ;;
  *)
    echo "Unexpected deployment event or ref" >&2
    exit 1
    ;;
esac

# Non-interactive CLI versions return deployment metadata instead of a bare URL.
url=$(node -e '
  const data = JSON.parse(require("node:fs").readFileSync(0, "utf8"));
  const host = data.url ?? data.deployment?.url ?? data.result?.url;
  if (typeof host === "string" && /^(https:\/\/)?[a-zA-Z0-9.-]+\/?$/.test(host)) {
    console.log(host.startsWith("https://") ? host : "https://" + host);
  }
' <<< "$deployment")
if [[ -n "$url" ]]; then
  echo "url=$url" >> "$GITHUB_OUTPUT"
  echo "Website deployment: $url" >> "$GITHUB_STEP_SUMMARY"
else
  echo "::warning::Deployment succeeded but the CLI did not return a recognized URL"
fi
