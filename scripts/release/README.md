# Releasing Tokonomi

Run the commands from the repository root. Use Rust stable with Clippy and
rustfmt, Node 24, the pnpm version in `web/package.json`, Python 3.11+, Git,
`just`, and a signed-in GitHub CLI (`gh auth status`).

If `python3` is older than 3.11, you can run a release recipe with a newer
interpreter on your PATH. For example, with uv installed, use
`uv run --no-project --python 3.12 just release-list`.

## Branches and releases

Pushing a branch, merging a pull request, or creating a tag never starts
**Native release**. Use a feature branch or `v1-staging` to prepare changes.
Merge the changes you want to test into `main`. Only a manual dispatch on
`AryanK1511/tokonomi` at `main` can start the release jobs.

| Action | What it publishes | Where it gets the build |
| --- | --- | --- |
| `rc` | A public GitHub prerelease, then `Formula/tokonomi-rc.rb` | The exact tip of `origin/main` supplied by `just release-rc` |
| `promote` | A stable GitHub release, then `Formula/tokonomi.rb` | The selected successful RC, even if `main` has advanced |
| `homebrew` | Only the stable formula on `AryanK1511/homebrew-tap` at `main` | The latest published stable release |

The `release` and `homebrew` environments keep the signing key and tap token
separate. Both restrict access to jobs running from `main`.

## What ships

Each release uploads **12 files** to GitHub. For a manual install, choose the
archive for your OS and CPU and keep `release.json` next to the executable.

| Files | Purpose |
| --- | --- |
| Four `.tar.gz` archives and one Windows `.zip` | Each contains the executable and its `release.json`. |
| Five `.release.json` files | The updater can switch a tested candidate to stable without downloading the same executable again. |
| `SHA256SUMS` and `SHA256SUMS.sig` | The signature authenticates the label and all 15 hashes, three per platform. |

The `.bin` names in `SHA256SUMS` refer to the executables **inside** the
archives. The native build jobs pass those files to the publisher internally.
For manual verification, authenticate the manifest with the project's pinned
key first. Check each archive and its separate metadata before extracting,
then compare the extracted executable with its `.bin` hash and the embedded
metadata with the separate file. Running `shasum -c SHA256SUMS` directly on
the downloads would report five missing files.

## Try it locally

`just release-build` builds the web dashboard and packages the optimized CLI
for this computer. It prints the archive path under `target/dist/`. This
standalone build has no release label or self-upgrade metadata.

`just release-check` checks the version against GitHub, runs the Rust and
web checks, then builds and exercises the package in a temporary home.
Neither command publishes anything.

## Set up signing once

In **AryanK1511/tokonomi → Settings → Environments**, create `release` and
`homebrew`. Restrict deployments for each to the `main` branch.
Use a trusted machine with OpenSSL. Keep the private key outside the checkout
and back it up securely. Run the following once in Bash or Zsh. The new
directory must not already exist.

```sh
(
  set -euo pipefail
  umask 077
  keydir="$HOME/.tokonomi-signing"
  mkdir "$keydir"
  openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:3072 -out "$keydir/signing.pem"
  openssl rsa -in "$keydir/signing.pem" -RSAPublicKey_out -outform DER -out "$keydir/public.der"
  python3 scripts/release/pin-key.py "$keydir/public.der"
  openssl pkcs8 -topk8 -nocrypt -in "$keydir/signing.pem" -outform DER |
    openssl base64 -A |
    gh secret set TOKONOMI_SIGNING_KEY --env release --repo AryanK1511/tokonomi
)
```

If uploading fails, retry the final pipeline with the same key. Keep the
private key and its base64 encoding out of Git and logs. Review and commit
the public key changes in `scripts/release/public-key.b64`, `install.sh`
and `install.ps1` together. The CLI embeds that key at compile time.
Changing keys later requires a migration for existing installations.

Create a fine-grained GitHub token with **Contents → Read and write** for
**AryanK1511/homebrew-tap** only. Paste it into the hidden prompt from this command.

```sh
gh secret set TOKONOMI_TAP_TOKEN --env homebrew --repo AryanK1511/tokonomi
```

## Ship a version

1. Set the target stable version in the root `Cargo.toml`, update `Cargo.lock`
   if needed, and run `just release-check`. Merge the reviewed changes to
   `main`, including the workflow and pinned public key.
2. From a clean checkout at the tip of `origin/main`, run `just release-rc`.
   Follow **Actions → Native release**. GitHub checks and packages all five
   targets before making the candidate public. Use `just release-list` to
   see the labels and URLs. A star marks each channel's current selection.
3. Wait for the Homebrew job to verify, install, test and push the RC formula.
   Test on another machine with `brew install aryank1511/tap/tokonomi-rc`.
   With the installer from the trusted checkout, run `sh install.sh --channel rc`
   on Linux or macOS (Python 3 and OpenSSL) or `.\install.ps1 -Channel rc`
   in Windows PowerShell. For a specific
   candidate use `--version 0.1.0-rc.1` or `-Version 0.1.0-rc.1`.
   Run `tokonomi --version` and `tokonomi hub serve --no-scan`.
4. For fixes, keep the target version, merge the changes, and repeat step 2.
   Use `brew update` followed by `brew upgrade tokonomi-rc` for Homebrew or
   `tokonomi upgrade rc` for the installer. For a transient failure, rerun
   the failed jobs with `gh run rerun RUN_ID --failed` to reuse the RC number.
5. Once satisfied, run `just release-promote 0.1.0-rc.1`, substituting the
   tested label. GitHub verifies and republishes the same executable bytes
   with stable metadata. The Homebrew job then tests and pushes the formula.

### Retry a tap update

For a failed Homebrew job on an RC run, use `gh run rerun RUN_ID --failed`.
Promotion checks that original run. For a published stable version, you can
also run `just release-homebrew 0.1.0` with the stable label. The tap job
verifies the signed downloads again, rejects superseded labels and skips
an identical formula.

## Stable installs

Run the installer without arguments for stable, then use `tokonomi upgrade`
for future stable releases. Channel choices apply to one command.
Once a stable release is available, Homebrew users can run
`brew install aryank1511/tap/tokonomi` and later `brew upgrade tokonomi`.
The RC formula stays on the last published candidate until the next RC.
Promotion never switches existing Homebrew installations between channels.

Both formulas provide the same `tokonomi` command. To switch from RC to
stable, stop any foreground processes and run the following after stable ships.

```sh
tokonomi uninstall
brew unlink tokonomi-rc
brew install aryank1511/tap/tokonomi
tokonomi --version
```

If stable is already installed, use `brew link tokonomi` in place of the
install command. To switch back, unlink `tokonomi` and link `tokonomi-rc`.
Reinstall any managed services you were using. Both formulas use the same
config and local store. Back them up before switching builds.

`tokonomi uninstall` removes managed services and preserves user data.
Use `tokonomi uninstall --purge` to review and confirm local data deletion.
For Homebrew, run the Tokonomi uninstall command before `brew uninstall tokonomi`
or `brew uninstall tokonomi-rc` to clean up services. For manual archives,
remove the binary and adjacent `release.json` yourself after service cleanup.
