# Native releases and installation

The release commands run in the Tokonomi checkout. GitHub Actions publishes public **Tokonomi Releases** on GitHub Releases. The installers and installed CLI manage one user's copy on one **Machine**. Homebrew owns its own packages.

See [build identity](../docs/adr/0010-promote-tested-executables.md), [configuration](config.md), [Agent](agent.md), [Hub](hub.md), [dashboard assets](web.md) and [store compatibility](store.md). V1 excludes Docker, nightly builds, automatic updates, custom installer destinations, Homebrew Core submission, Apple notarization, OS publisher certificates and Windows service installation.

## Release identity and selection

`V` denotes the numeric workspace version `MAJOR.MINOR.PATCH` in the root `Cargo.toml`. A release label is `V` or `V-rc.N`, where `N` starts at 1. Components are unsigned decimal integers with no leading zeroes except zero itself. Git tags prefix labels with `v`. CLI arguments and installer options use the label without that prefix.

- `R-REL-1` [proptest, negative]: The release commands and clients shall compare version components and RC numbers numerically, order every candidate below its own stable version and reject malformed labels or unknown channels before making changes.
- `R-REL-2` [golden, negative]: When a client requests the default or `stable` channel, it shall select the highest published stable version or report that none exists with instructions for explicitly requesting `rc`, without installing a candidate.
- `R-REL-3` [proptest, negative]: When a client requests `rc`, it shall select the highest candidate number for the highest target version above the highest stable version, considering all targets before the first stable release and reporting no active candidate without changing the installation if none qualifies.
- `R-REL-4` [golden, negative]: When a client requests an exact label, it shall select only that published release, including a superseded candidate, or report that the label is unavailable without substituting another release.
- `R-REL-5` [negative]: The installers and CLI shall exclude drafts, failed attempts and unrelated tags from selection, retain no channel preference and perform no background update checks or installs.
- `INV-8` [golden, differential]: The executable bytes for each platform in a promoted **Tokonomi Release** shall equal those in the selected candidate, including after installation through Homebrew.

## Native packages

| Platform | Archive |
| --- | --- |
| macOS Apple Silicon | `tokonomi-macos-arm64.tar.gz` |
| macOS Intel | `tokonomi-macos-x64.tar.gz` |
| Linux ARM64 | `tokonomi-linux-arm64.tar.gz` |
| Linux x64 | `tokonomi-linux-x64.tar.gz` |
| Windows x64 | `tokonomi-windows-x64.zip` |

- `R-REL-7` [golden]: The published archive for each platform shall contain one runnable `tokonomi` (`tokonomi.exe` on Windows) and adjacent `release.json` identifying its release label, full source commit, OS, architecture and executable SHA-256 digest.
- `R-REL-8` [golden, negative]: When publishing a release, the publisher shall sign `SHA256SUMS` with the release signing key and publish the detached signature alongside it. The signed entries shall bind the label and platform to the archive, executable and metadata digests so a client can authenticate any one of them independently. Each platform’s release metadata shall also be downloadable separately for metadata-only upgrades.
- `R-REL-10` [golden, negative]: When the user runs `tokonomi --version`, the CLI shall print `tokonomi <label> (<commit>)` offline using the installed metadata matched to the executable and an abbreviation of at least seven hexadecimal commit characters. A standalone executable with missing or inconsistent metadata shall remain usable and show its embedded base version and commit without claiming a verified release channel.
- `R-REL-11` [golden]: When the user requests top-level help, the CLI shall include `--version`, `upgrade [stable|rc|<label>]` and `uninstall [--purge]` alongside existing commands.

The **Agent** continues reporting the crate version under `R-POL-7` and `R-POL-8`. The local release label does not change that protocol.

## Homebrew & verification

- `R-REL-26` [golden, lint]: When generating `Formula/tokonomi.rb` for `AryanK1511/homebrew-tap`, the release tool shall verify the signed stable artifacts and emit verified stable URLs and archive checksums for macOS and Linux architectures, refusing unpublished versions, candidates or a rollback of an existing formula.
- `R-REL-56` [golden, negative]: When generating `Formula/tokonomi-rc.rb` for the same tap, the release tool shall verify the signed candidate artifacts and emit the candidate URLs and archive checksums for macOS and Linux architectures, refusing unpublished versions, stable releases and rollbacks.
- `R-REL-57` [golden]: The two formulas shall each install `bin/tokonomi` and `libexec/release.json` and declare a conflict with the other formula so only one provides the linked command at a time.
- `R-REL-58` [golden, negative]: When publishing a release or retrying a tap update, the publisher shall update only the formula for the selected channel and only for its current published label under `R-REL-2` or `R-REL-3`. An identical formula shall be a no-op. A different formula at the same version shall be rejected.
- `R-REL-35` [golden, negative]: The CLI updater and Tap publisher shall verify the checksum signature against a public key distributed independently of the downloaded release, then match the requested label, platform and required digests. Verification shall precede use of any release content. A key supplied solely by the release shall not establish trust.
- `R-REL-36` [negative]: If the signature, required checksum or metadata is missing, ambiguous or invalid, a download fails, or an archive contains unexpected paths or links, then the client shall reject it before executing downloaded code, changing the installation or stopping services. The client shall verify the archive before extraction and the staged executable and metadata before replacement.

## Upgrades and recovery

- `R-REL-38` [golden, negative]: When invoked as `tokonomi upgrade [stable|rc|<label>]`, the CLI shall default to stable, resolve the requested release and report the installed and target labels before replacement. An already matching verified installation shall remain unchanged.
- `R-REL-39` [golden, negative]: Where the installation came from a manually extracted release, the CLI shall support in-place upgrade with matching authenticated metadata. Where the executable is alone or its metadata cannot be verified against its published release, self-upgrade shall fail without replacement and explain how to restore a complete installation.
- `R-REL-40` [negative]: Where Homebrew owns the installation, the CLI shall refuse self-upgrade, leave Homebrew files and services untouched and direct the user to `brew upgrade tokonomi` for the stable formula or `brew upgrade tokonomi-rc` for the candidate formula.
- `R-REL-41` [golden, negative]: If a selected channel resolves below the installed label, then the client shall refuse the downgrade, show both labels and explain exact version selection. An explicit older label shall permit downgrade only after displaying a database compatibility warning.
- `R-REL-42` [golden, negative]: When upgrading a candidate to the stable release promoted from it, the client shall verify the installed executable against the signed stable digest and replace only verified release metadata without downloading the executable or restarting services. A different candidate build shall follow the full replacement path.
- `R-REL-43` [golden, negative]: When changing builds, the client shall stage and verify the complete replacement before stopping affected services, retain the previous executable and metadata through service verification and prevent concurrent replacements from mixing versions.
- `R-REL-44` [golden, negative]: Where macOS or Linux runs a **Hub** or **Agent** service from the installation being replaced, the client shall restart only those previously running services with their original arguments and check that each service manager reports the replacement process running. A **Hub** must also answer a local HTTP request. A failed start or failure to pass these checks within 30 seconds per service shall trigger recovery.
- `R-REL-45` [golden, negative]: Where a foreground process is running, the client shall leave it under user control and instruct the user to restart it manually. If an active executable blocks replacement, the client shall report how to stop it and retry without forcing termination.
- `R-REL-46` [golden, negative]: If replacement or service verification fails, then the client shall stop any affected replacement services, attempt to restore the prior executable and metadata together and restart previously running services from the restored installation. It shall exit nonzero, report the original failure and recovery outcome, and identify manual recovery steps for any unresolved failure.
- `R-REL-47` [negative]: The updater shall never downgrade, reset or delete the **Tokonomi Store**, **Trace Archive**, credentials or **Tokonomi Config**. If a migrated store prevents the previous build from starting under `R-DB-3`, recovery shall preserve it and report the incompatibility.

## Uninstallation and local data

- `R-REL-48` [golden, negative]: When invoked as `tokonomi uninstall`, the CLI shall stop and unregister only the current user's **Hub** and **Agent** services belonging to this installation, preserving the **Tokonomi Store**, **Trace Archive**, **Tokonomi Config**, credentials and pricing cache.
- `R-REL-49` [golden, negative]: Where the official installer owns the installation, uninstall shall remove its executable, release metadata and only PATH edits it can attribute to that installer, preserving shared directories and unrelated files.
- `R-REL-50` [golden, negative]: Where Homebrew owns the installation, uninstall shall perform the requested service and optional data cleanup without removing package files and direct the user to `brew uninstall tokonomi` for the stable formula or `brew uninstall tokonomi-rc` for the candidate formula. Direct Homebrew removal alone carries no guarantee of Tokonomi service cleanup.
- `R-REL-51` [golden, negative]: Where a user extracted an archive manually, uninstall shall perform the requested service and optional data cleanup and identify the executable and adjacent package metadata for manual removal without deleting the containing directory.
- `R-REL-52` [golden, negative]: When invoked with `uninstall --purge`, the CLI shall show the exact local paths proposed for deletion, disclose any detected custom database path that will be kept and require affirmative interactive confirmation before any uninstall action. Decline, end of input or missing interactive input shall leave services, files and PATH unchanged.
- `R-REL-53` [golden, negative]: When purge is confirmed, the CLI shall limit deletion to the standard **Tokonomi Store** and its SQLite sidecars, adjacent **Trace Archive**, default config and credentials and Tokonomi pricing caches under the standard roots below. It shall report failures and retained paths without claiming complete removal.
- `R-REL-54` [negative]: If cleanup cannot stop an affected service or exclude an active process using the data, then the CLI shall abort before deleting the installation or data and report how to retry.
- `R-REL-55` [negative]: The purge operation shall preserve custom database and archive locations, unrelated files, original **Tool** logs and data on every other **Machine**. It shall refuse deletion through escaping symlinks, junctions or redirected paths and leave ambiguous targets untouched.

Standard roots are `~/.local/share/tokonomi/` for `tokonomi.sqlite` and `traces/`, `~/.config/tokonomi/` for `config.json` and `credentials.json`, and `~/.cache/tokonomi/pricing/` plus `$XDG_CACHE_HOME/tokonomi/pricing/` when configured. A custom database path in **Tokonomi Config** does not authorize deletion at that path.
