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
- `INV-7` [negative, lint]: The release system shall retain each published tag, label, commit, release notes, signed checksums and files indefinitely without replacement, deletion or reuse of the label.
- `INV-8` [golden, differential]: The executable bytes for each platform in a promoted **Tokonomi Release** shall equal those in the selected candidate, including after installation through Homebrew.

## Native packages

| Platform | Archive |
| --- | --- |
| macOS Apple Silicon | `tokonomi-macos-arm64.tar.gz` |
| macOS Intel | `tokonomi-macos-x64.tar.gz` |
| Linux ARM64 | `tokonomi-linux-arm64.tar.gz` |
| Linux x64 | `tokonomi-linux-x64.tar.gz` |
| Windows x64 | `tokonomi-windows-x64.zip` |

- `R-REL-6` [golden, lint]: When building a package, the builder shall build the dashboard from the locked web dependencies before compiling the optimized Hub-enabled `tokonomi-cli` with the Rust lockfile, embedding the target version and source commit in the executable.
- `R-REL-7` [golden]: The published archive for each platform shall contain one runnable `tokonomi` (`tokonomi.exe` on Windows) and adjacent `release.json` identifying its release label, full source commit, OS, architecture and executable SHA-256 digest.
- `R-REL-8` [golden, negative]: When publishing a release, the publisher shall sign `SHA256SUMS` with the release signing key and publish the detached signature alongside it. The signed entries shall bind the label and platform to the archive, executable and metadata digests so a client can authenticate any one of them independently. Each platform’s release metadata shall also be downloadable separately for metadata-only upgrades.
- `R-REL-9` [negative, lint]: If the signing key is unavailable or signature verification fails, then the publisher shall stop before publication. The private key shall remain confined to the signing environment and absent from packages, logs and test fixtures.
- `R-REL-10` [golden, negative]: When the user runs `tokonomi --version`, the CLI shall print `tokonomi <label> (<commit>)` offline using the installed metadata matched to the executable and an abbreviation of at least seven hexadecimal commit characters. A standalone executable with missing or inconsistent metadata shall remain usable and show its embedded base version and commit without claiming a verified release channel.
- `R-REL-11` [golden]: When the user requests top-level help, the CLI shall include `--version`, `upgrade [stable|rc|<label>]` and `uninstall [--purge]` alongside existing commands.

The **Agent** continues reporting the crate version under `R-POL-7` and `R-POL-8`. The local release label does not change that protocol.

## Local checks and publication

- `R-REL-12` [golden, negative]: When invoked on any branch, `just release-build` shall produce a host-platform production archive and print its path without requiring publication credentials, changing remote state or representing a local build as a published release.
- `R-REL-13` [golden, negative]: When invoked on any branch, `just release-check` shall validate the workspace version and eligibility against published versions, run `scripts/hooks/verify.sh`, `just web-test` and `pnpm -C web typecheck`, build the local package and run the package checks below without publishing. Any failed or unavailable check shall produce a nonzero exit naming the failed step.
- `R-REL-14` [golden, negative]: When testing a package, the checker shall install it in an isolated user environment, exercise version, help and `local --no-scan`, start the packaged **Hub** on loopback with `--no-scan`, fetch the dashboard and its referenced application assets, stop the process and exercise uninstall. A placeholder under `R-UI-7`, missing asset, failed command or leftover installation shall fail the check.
- `R-REL-15` [negative, lint]: While executing release tests, the checker shall isolate home, configuration, data, credentials, caches, PATH edits and service registrations from the real user's environment and clean up test processes on both success and failure.
- `R-REL-16` [golden, negative]: When the maintainer runs `just release-rc`, the release workflow shall accept only a clean checkout at the freshly resolved tip of `origin/main` with a valid workspace version above every published stable version. It shall pin that commit for the entire attempt.
- `R-REL-17` [proptest, negative]: When starting a new candidate attempt, the workflow shall reserve one more than the highest previously reserved RC number for that target (1 if absent), preventing concurrent attempts from assigning the same label to different builds.
- `R-REL-18` [golden, negative]: When retrying a failed attempt, the workflow shall permit reuse of its unpublished number only at its original commit. A changed commit shall require a new number.
- `R-REL-19` [lint, negative]: When a candidate is requested, GitHub Actions shall independently verify the pinned source with the Rust and web gates and run the applicable build and package checks on all five target platforms before making candidate assets public.
- `R-REL-20` [golden, negative]: If any target, required check, signature, upload or final eligibility check fails, then publication shall fail without exposing a partial release or advancing either channel. The workflow shall report the failed step and identify the attempt for retry. Tap publication after stable release follows `R-REL-27`.
- `R-REL-21` [golden, lint]: When all candidate checks pass, the workflow shall publish the complete candidate as a public GitHub prerelease with release notes and a tag at the pinned commit, leaving GitHub Latest and Homebrew unchanged.
- `R-REL-22` [golden, negative]: When the maintainer runs `just release-promote V-rc.N`, the workflow shall require that exact published candidate, successful checks for its commit, all five verified packages and a target above every published stable version. A newer candidate or a later commit on `main` shall not disqualify it.
- `R-REL-23` [golden, negative]: When promotion passes verification, the workflow shall tag the candidate commit as `vV`, repackage the verified executables with stable metadata, sign the new checksums and publish the complete stable release as GitHub Latest without recompiling. Competing promotions shall not overwrite or move an existing release.
- `R-REL-24` [golden, lint]: The workflows shall require explicit maintainer initiation for candidate creation and promotion. A push, merge, elapsed time or passing check alone shall not initiate either publication.
- `R-REL-25` [golden]: When the maintainer runs `just release-list`, the command shall list published labels, channel, source commit and release URL in descending version order and identify the current stable and active RC selections.

## Homebrew

- `R-REL-26` [golden, lint]: When stable publication succeeds, the workflow shall generate, test and push `Formula/tokonomi.rb` to `AryanK1511/homebrew-tap` using verified stable URLs and archive checksums for both macOS and Linux architectures. The formula shall install the matching executable and metadata through `brew install aryank1511/tap/tokonomi`.
- `R-REL-27` [negative]: If generation, testing or publishing the formula fails, then the workflow shall retain the stable GitHub release, report partial completion with a nonzero exit and print `just release-homebrew V` for recovery.
- `R-REL-28` [golden, negative]: When retrying with `just release-homebrew V`, the workflow shall verify the published stable artifacts and repeat only the formula step, accepting an already matching formula without a new commit and refusing unpublished versions, RCs or a rollback of the Tap.

## Installation and verification

| Official installer | Destination | Selection |
| --- | --- | --- |
| `install.sh` on macOS and Linux | `~/.local/bin/tokonomi` | `--channel stable\|rc` or `--version <label>` |
| `install.ps1` on Windows | `%LOCALAPPDATA%\Tokonomi\bin\tokonomi.exe` | `-Channel stable\|rc` or `-Version <label>` |

- `R-REL-29` [golden, negative]: When invoked without a selector, each official installer shall request stable. It shall accept exactly one channel or exact version override, reject conflicting selectors and custom destination arguments, and require no administrator privileges.
- `R-REL-30` [golden, negative]: When installing on a supported platform, the installer shall select only the matching OS and CPU archive and use the fixed per-user destination above. Unsupported targets shall fail before modifying the user's environment.
- `R-REL-31` [negative]: If another installation is visible on PATH or the destination executable or metadata belongs to another installation, then the installer shall stop before overwriting files or creating a second copy, name the conflicting path and explain how to update or switch.
- `R-REL-32` [golden, negative]: Where the official installer recognizes its own installation, it shall apply the same selection, downgrade, verification, service and recovery rules as `tokonomi upgrade` in place.
- `R-REL-33` [golden, negative]: When installation succeeds, the installer shall add the destination directory to the user's PATH only if absent, preserve existing entries and shell configuration, identify its own additions for removal and show how to use Tokonomi in the current terminal.
- `R-REL-34` [negative]: If a fresh installation fails, then the installer shall undo only its own changes and report the failed step and any incomplete cleanup without removing pre-existing files or PATH entries.
- `R-REL-35` [golden, negative]: The official installers, CLI updater and Tap publisher shall verify the checksum signature against a public key distributed independently of the downloaded release, then match the requested label, platform and required digests. Verification shall precede use of any release content. A key supplied solely by the release shall not establish trust.
- `R-REL-36` [negative]: If the signature, required checksum or metadata is missing, ambiguous or invalid, a download fails, or an archive contains unexpected paths or links, then the client shall reject it before executing downloaded code, changing the installation or stopping services. The client shall verify the archive before extraction and the staged executable and metadata before replacement.
- `R-REL-37` [negative]: The installers shall leave collection, enrollment, service installation and creation of the **Tokonomi Store** to explicit user commands. Installation alone shall not read **Tool** logs or begin sync.

## Upgrades and recovery

- `R-REL-38` [golden, negative]: When invoked as `tokonomi upgrade [stable|rc|<label>]`, the CLI shall default to stable, resolve the requested release and report the installed and target labels before replacement. An already matching verified installation shall remain unchanged.
- `R-REL-39` [golden, negative]: Where the installation came from a manually extracted release, the CLI shall support in-place upgrade with matching authenticated metadata. Where the executable is alone or its metadata cannot be verified against its published release, self-upgrade shall fail without replacement and explain how to restore a complete installation.
- `R-REL-40` [negative]: Where Homebrew owns the installation, the CLI shall refuse self-upgrade, leave Homebrew files and services untouched and direct the user to `brew upgrade tokonomi`.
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
- `R-REL-50` [golden, negative]: Where Homebrew owns the installation, uninstall shall perform the requested service and optional data cleanup without removing package files and direct the user to `brew uninstall tokonomi`. Direct Homebrew removal alone carries no guarantee of Tokonomi service cleanup.
- `R-REL-51` [golden, negative]: Where a user extracted an archive manually, uninstall shall perform the requested service and optional data cleanup and identify the executable and adjacent package metadata for manual removal without deleting the containing directory.
- `R-REL-52` [golden, negative]: When invoked with `uninstall --purge`, the CLI shall show the exact local paths proposed for deletion, disclose any detected custom database path that will be kept and require affirmative interactive confirmation before any uninstall action. Decline, end of input or missing interactive input shall leave services, files and PATH unchanged.
- `R-REL-53` [golden, negative]: When purge is confirmed, the CLI shall limit deletion to the standard **Tokonomi Store** and its SQLite sidecars, adjacent **Trace Archive**, default config and credentials and Tokonomi pricing caches under the standard roots below. It shall report failures and retained paths without claiming complete removal.
- `R-REL-54` [negative]: If cleanup cannot stop an affected service or exclude an active process using the data, then the CLI shall abort before deleting the installation or data and report how to retry.
- `R-REL-55` [negative]: The purge operation shall preserve custom database and archive locations, unrelated files, original **Tool** logs and data on every other **Machine**. It shall refuse deletion through escaping symlinks, junctions or redirected paths and leave ambiguous targets untouched.

Standard roots are `~/.local/share/tokonomi/` for `tokonomi.sqlite` and `traces/`, `~/.config/tokonomi/` for `config.json` and `credentials.json`, and `~/.cache/tokonomi/pricing/` plus `$XDG_CACHE_HOME/tokonomi/pricing/` when configured. A custom database path in **Tokonomi Config** does not authorize deletion at that path.
