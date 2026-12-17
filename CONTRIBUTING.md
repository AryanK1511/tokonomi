# Contributing to Tokonomi

Please follow our [code of conduct](CODE_OF_CONDUCT.md) in all project discussions and reviews.

Open an [issue](https://github.com/AryanK1511/tokonomi/issues) for a bug or to discuss a larger change. For a bug, include the Tokonomi version, your operating system, what you expected, and steps to reproduce it. Use synthetic or redacted examples for usage records and Trace content. See [SECURITY.md](SECURITY.md) for private vulnerability reporting.

Fork the repo, make your changes on a branch, and open a pull request against `main`. Describe what changed, why, and what you ran to verify it. Pull requests require one approval. A repository admin can override the approval from the pull request when needed.

## Develop locally

Install [Rust via rustup](https://rustup.rs/), Node.js 22 or newer, pnpm 12.28.0, [just](https://just.systems/) and curl. From the repository root, run

```sh
just dev
```

This installs web dependencies, builds the UI and starts the Hub at [127.0.0.1:7742](http://127.0.0.1:7742). Enter the Setup Code from the terminal to create your Hub Owner account. Run `just hub setup-code` if the code expires.

**Collection is on by default.** The Hub imports existing usage and captures traces that can contain secrets. To [review privacy settings](https://tokonomi.sh/docs/privacy) before the first scan, start with `just dev --no-scan`, save your settings, then stop the Hub with Ctrl+C and run `just dev`.

Run `just` for all recipes. Cargo's `-p` selects the package and `--` passes the remaining arguments to Tokonomi. For example, `cargo run -p tokonomi-cli -- --help` lists the CLI commands.

| Command | Purpose |
| --- | --- |
| `just local --by model` | Scan local logs and print a usage report. Add `--no-scan` to read stored data. |
| `just agent --once` | Run one collection pass and sync eligible records if enrolled. |
| `just web-dev` | Start Vite at [localhost:5173](http://localhost:5173) with live reload. Keep the Hub running on port 7742 in a separate terminal. |
| `just hub serve` | Rebuild Rust and reuse the built UI. Run `just dev` to include frontend edits. |
| `just build-hub` | Build the UI and the Hub-enabled CLI at `target/debug/tokonomi`. |
| `just check` | Type-check the Rust workspace. |

The Hub and Agent watch for file changes and rescan every five minutes by default. Some apps keep SQLite files open. If the OS delays the change notification, the next scan picks up the committed records.

The Hub and Agent pick up source, watcher and capture changes on subsequent scans. Restart after changing `db_path` or `hub.local_collection`. Command-line overrides take precedence.

**Pre-release data** · V1 starts with a [fresh Diesel schema](crates/store/migrations). It refuses incompatible databases and never automatically resets them. Stop Tokonomi and back up your data and config before switching versions. Use a fresh data directory and compatible config.

**Reset** · Run `just reset` and review the paths before confirming. It stops your local Tokonomi services and processes, including their workers, then permanently deletes the listed data, config, credentials and pricing cache. If processes are still running after 30 seconds, it aborts before deletion. Custom database paths require separate handling.

### Public website

The public homepage and documentation live in `website/`. They run independently of the Hub dashboard in `web/`. Use Node.js 24 and pnpm 12.28.0.

```sh
pnpm -C website install --frozen-lockfile
pnpm -C website dev
```

Open [localhost:3000](http://localhost:3000). Edit guides in `website/content/docs/` and their navigation order in `meta.json`. The homepage demo uses synthetic data and needs no running Hub.

Run `just website-check` to install, typecheck, build and smoke test the site in a disposable copy. See [website deployment](scripts/website/README.md) for the GitHub Actions and Vercel setup.

## Verify changes

Before opening a pull request, run the checks that cover your change:

```sh
scripts/hooks/verify.sh
just _test-home just web-test
pnpm -C web typecheck
```

For public website changes in `website/`, run `just website-check`. The [project guide](AGENTS.md) explains where to find the subsystem specs and how to propose changes to behavior.
