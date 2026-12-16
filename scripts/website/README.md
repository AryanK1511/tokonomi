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
```

It uses a temporary HOME and XDG directories, excludes local `.env*` files,
dependencies, generated Fumadocs files and build outputs, and disables Next.js
telemetry. Source symlinks are rejected so commands cannot write back through
them. The original worktree is untouched; temporary files are removed on
success or failure. Dependencies may require network access. This is a source
snapshot. Rerun the check if you edit the site during verification.

This command is provider-neutral and needs no Vercel CLI or credentials. It
discards the build output: it verifies source rather than producing a portable
deployment archive. A local pass does not validate Vercel's hosted integration.

## Native Vercel Git integration

`website/vercel.json` selects Next.js, a frozen install, and
`pnpm typecheck && pnpm build`. A typecheck failure prevents the production
build from running. Vercel handles Next.js output, functions and static assets;
leave Output Directory at the framework default. Do not configure `out/`, a
static export, a CLI deployment job, or a second GitHub Actions deployment.

The Git integration creates previews for non-production branch pushes,
including updates to PRs; it is not restricted to branches with an open PR.
Commits on `main` create production deployments. Both use the same checks.
See [Vercel Git integration](https://vercel.com/docs/git) and
[build settings](https://vercel.com/docs/builds/configure-a-build).

### Configure the Vercel project

Clicking Deploy starts a deployment. Configure the project before the first build.

1. In the intended Vercel account/team, import the Tokonomi Git repository
   using the native Git integration. Grant the Vercel GitHub App access to
   this repository as needed. Use a separate project for the public website.
2. Before the first deployment, set **Root Directory** to `website` and
   **Framework Preset** to Next.js. Keep access to files outside the root
   disabled for this independent app. The `vercel.json` belongs inside that
   root, not at the repository root.
3. Set **Node.js Version** to **24.x** in Build and Deployment settings.
   If the application later adds `engines.node`, use `24.x`; package.json
   can override the dashboard selection. See
   [supported Node versions](https://vercel.com/docs/functions/runtimes/node-js/node-js-versions).
4. Set the non-secret environment variable **ENABLE_EXPERIMENTAL_COREPACK=1**
   for both **Preview** and **Production** before building. This makes Vercel
   honor `packageManager: pnpm@12.28.0` instead of inferring an older pnpm
   from the lockfile or custom install command. Check the first build log
   reports the pinned version. See [package managers](https://vercel.com/docs/package-managers).
5. Confirm the effective install and build commands match `vercel.json`.
   Keep Output Directory at the Next.js default and install devDependencies
   so TypeScript is available. No application credentials are prescribed by
   this configuration.
6. In **Settings → Environments → Production → Branch Tracking**, explicitly
   select `main`. Keep automatic Git deployments enabled for preview branches.
   Leave any Ignored Build Step unset initially so it cannot skip these checks.
7. When activation is authorized, inspect a PR preview: verify successful
   install, typecheck and build logs; open the home page and documentation;
   test navigation, search, static assets and a missing route. Confirm the PR
   links to the expected preview commit. Then verify a `main` deployment is
   labeled Production. Add a custom domain and DNS only in a later authorized
   hosting step.

The native Vercel deployment status supplies PR feedback. If merge blocking
is desired, select the actual website project's Vercel check in GitHub branch
protection after its first run; its name depends on the project. This is a
separate dashboard change and has not been made here.
