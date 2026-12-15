# Releasing Tokonomi

Run the commands from the repository root. Use Rust stable with Clippy and
rustfmt, Node 24, the pnpm version in `web/package.json`, Python 3.11+, Git,
`just`, and a signed-in GitHub CLI (`gh auth status`).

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
3. Test on another machine. With the installer from the trusted checkout,
   run `sh install.sh --channel rc` on macOS or Linux (Python 3 and OpenSSL),
   or `.\install.ps1 -Channel rc` in Windows PowerShell. For a specific
   candidate use `--version 0.1.0-rc.1` or `-Version 0.1.0-rc.1`.
   Run `tokonomi --version` and `tokonomi hub serve --no-scan`.
4. For fixes, keep the target version, merge the changes, and repeat step 2.
   Use `tokonomi upgrade rc` on test machines. For a transient failure, rerun
   the original GitHub Actions run at its original commit to reuse its number.
5. Once satisfied, run `just release-promote 0.1.0-rc.1`, substituting the
   tested label. GitHub verifies and republishes the same executable bytes
   with stable metadata. The Homebrew job then tests and pushes the formula.
   If only Homebrew fails, run `just release-homebrew 0.1.0` with the stable version.

## Stable installs

Run the installer without arguments for stable, then use `tokonomi upgrade`
for future stable releases. Channel choices apply to one command.
Homebrew users can run `brew install aryank1511/tap/tokonomi` and later
`brew upgrade tokonomi`.

`tokonomi uninstall` removes managed services and preserves user data.
Use `tokonomi uninstall --purge` to review and confirm local data deletion.
For Homebrew, run the Tokonomi uninstall command before `brew uninstall tokonomi`
to clean up services. For manual archives, remove the binary and adjacent
`release.json` yourself after service cleanup.
