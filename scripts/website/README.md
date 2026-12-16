# Public website verification and Vercel setup

This pipeline owns only the independent Next.js 16 + Fumadocs public website
in `website/`. The Hub dashboard in `web/` and native releases are separate.

## Verify locally

Put Node **24.x**, pnpm **12.28.0**, Python **3.9+**, and optionally `just`
on PATH. Keep `website/package.json` pinned to `"packageManager":
"pnpm@12.28.0"`. The runner checks the actual Node and pnpm versions before
installing dependencies. A Corepack shim may download the pinned pnpm first.

Run the check from the repository root.

```sh
just website-check
# Equivalent without just:
python3 scripts/website/verify.py
```

The runner copies the source into a temporary directory, then runs these
commands there, in order, stopping at the first failure:

```sh
pnpm install --frozen-lockfile
pnpm typecheck
pnpm build
pnpm test
```

It uses a temporary HOME and XDG directories, excludes local `.env*` files,
dependencies, generated Fumadocs files and build outputs, and disables Next.js
telemetry. Source symlinks are rejected so commands cannot write back through
them. The original worktree is untouched; temporary files are removed on
success or failure. Dependencies may require network access. This is a source
snapshot. Rerun the check if you edit the site during verification.

This command is provider-neutral and needs no Vercel CLI or credentials. It
discards the build output: it verifies source rather than producing a portable
deployment archive. The smoke test starts the production server on loopback and checks the homepage, guides, search and a missing page.

## GitHub Actions

[Website](../../.github/workflows/website.yml) verifies changes to the public site,
its scripts and the workflow on pull requests into `main` and pushes to `main`.
You can also run it manually on `main` for a production deploy. The native
release workflow and the Hub dashboard in `web/` are independent.

The verification job runs without deployment credentials. The deployment job
requires a successful verification and uses a fresh checkout. Only pull requests
from branches in this repository get previews. Fork and Dependabot pull requests
run verification only. Only trusted contributors should be able to push branches
because the build can access the preview environment's credentials.

[deploy-vercel.sh](deploy-vercel.sh) pulls settings for the target environment,
builds the Vercel output on the runner and uploads it with `--prebuilt`. Look for
the deployment URL in the Actions summary and the GitHub environment. To change
providers, replace the deploy step and its credentials. The verification job uses
only Node, pnpm and Python.

## First deployment

1. Create a dedicated Next.js project named `tokonomi` in the intended Vercel team
   without importing a Git repository. Use Node 24.x. Link from the `website/`
   directory with the project root set to `.`. The CLI runs inside `website/`.
   [vercel.json](../../website/vercel.json) also disables automatic Git deployments.
2. Configure GitHub environments `website-production` and `website-preview`.
   Restrict production to the branch `main` and preview to `refs/pull/*/merge`.
   Put `VERCEL_PROJECT_ID`, `VERCEL_ORG_ID` and `VERCEL_TOKEN` in each environment.
   Get the IDs from the linked project's `.vercel/project.json`. Use separate
   [project-scoped tokens](https://vercel.com/account/tokens) and keep them out
   of source control, logs and chat.
3. Leave the repository variable `WEBSITE_DEPLOYMENTS` unset. Run the Website
   workflow manually on `main` and confirm the production deployment succeeds.
   Vercel treats the [first deployment](https://vercel.com/docs/git/external-pipelines)
   as production, even for a preview command.
4. Set the Actions repository variable `WEBSITE_DEPLOYMENTS` to `enabled` to
   activate automatic previews and production deployments. Delete the variable
   to pause automatic publishing while keeping checks and manual deployment available.

To rotate a token, replace the corresponding environment secret, verify the next
deployment and revoke the old token in Vercel.
