# Tokonomi

## Setting up your local development environment

### Prerequisites

- [rustup](https://rustup.rs/) manages Rust and Cargo. This repo's [toolchain file](rust-toolchain.toml) selects stable Rust and includes rustfmt and Clippy.
- [Cargo Nextest](https://nexte.st/docs/installation/pre-built-binaries/) is the test runner used by the verification script. With Homebrew, install it using `brew install cargo-nextest`.
- Node.js and pnpm 12.28.0 are used for the web UI.
- Install `just` with `brew install just` to use the development shortcuts.

### Development shortcuts

Run `just` from the repo root to list the recipes.

| Command | What it does |
| --- | --- |
| `just local --by model` | Scan your local tool logs and report usage by model. |
| `just agent --once` | Run one collection pass. Omit `--once` to keep watching. |
| `just hub serve` | Start the Hub and collect local logs. Add `--no-scan` to serve existing data only. |
| `just hub-scratch` | Start an empty Hub. Its temporary database and config are removed when it stops. |
| `just web-install` then `just web-dev` | Install web dependencies and start Vite in a second terminal. |
| `just build-hub` | Build the web UI and package it into the Rust build. |
| `just test`, `just web-test`, `just verify` | Run the Rust tests, web tests, or Rust verification gate. |
| `just migrate` | Apply the app's local-store migrations without scanning tool logs. |

To start fresh, stop the agent and Hub, then run `just reset`. It shows the default Tokonomi data, config, and cache directories and asks before deleting them. For databases or configs saved at custom paths, handle those files separately. Run `just local --no-scan` to check the empty database before a normal scan re-imports your logs.

The Tokonomi Store schema is `UNIFIED_SCHEMA_SQL` in `crates/store/src/unified/schema.rs`; it is created when the store first opens.

### Upgrading Hub project exclusions

The Hub now matches incoming Usage Events using the same rules as the Agent. Before upgrading, check `hub.logging.exclude_projects` and each Machine’s `logging.exclude_projects` overrides. The Hub warns on load and leaves your config unchanged.

| Previous pattern | Use this to keep the previous coverage |
| --- | --- |
| `/` | `/*` excludes all absolute paths. |
| `/work/private/` | `/work/private` excludes the directory and its descendants. |
| `/work/private/*` | `/work/private` also excludes the directory itself. Keep `/work/private/*` for descendants only. |

### Build and run the CLI

From the repository root, run the local usage report:

```sh
cargo run -p tokonomi-cli -- local
```

Cargo downloads missing Rust dependencies, builds the CLI, and runs it. There is no separate dependency install step. If you only want to download dependencies ahead of time, use `cargo fetch --locked`. The optional `--locked` flag makes Cargo stop if it would need to update `Cargo.lock`.

`-p` is short for `--package`. It selects `tokonomi-cli` from the Rust workspace. The standalone `--` passes everything after it to Tokonomi. For example, `cargo run -p tokonomi-cli -- --help` lists Tokonomi's commands.

`local` scans supported coding-tool logs and prints a usage report. By default, it saves usage in `~/.local/share/tokonomi/tokonomi.sqlite`. To read the existing data without rescanning the logs, add `--no-scan` after `local`.

To build once and run the executable directly:

```sh
cargo build -p tokonomi-cli
./target/debug/tokonomi local --no-scan --by model
```

After a Rust edit, rebuild before running the executable again, or use `cargo run` to build and run in one step. For a quick compiler check while editing the Tokonomi Store, run `cargo check -p tokonomi-store`. Think of it like `tsc --noEmit`. It checks the code for compiler errors without producing the final executable or running tests.

### Run the tests

From the repository root, run all Rust tests with Nextest:

```sh
cargo nextest run --workspace
```

Use `cargo nextest run -p tokonomi-store` to run just the Tokonomi Store tests. You can also use Rust's built-in runner with `cargo test --workspace` or `cargo test -p tokonomi-store`.

Run the full Rust verification gate before submitting a change:

```sh
scripts/hooks/verify.sh
```

The gate checks formatting, runs Clippy and the Rust tests, and verifies links between spec requirements and tests. It uses `cargo test` when Nextest is unavailable.

### Run the dashboard locally

In one terminal at the repository root, start the Hub with a scratch database and config:

```sh
hub_dev_dir=$(mktemp -d)
cargo run -p tokonomi-cli -- hub serve --no-scan --db "$hub_dev_dir/tokonomi.sqlite" --config "$hub_dev_dir/config.json"
```

To serve the dashboard over your own machine's data instead, run `cargo run -p tokonomi-cli -- hub serve`. The Hub watches local logs by default, so you can run it without a separate Agent. Set `hub.local_collection` to `false` in config.json or pass `--no-scan` to disable collection. For a background service, use `tokonomi hub install-service` with the same optional flag. Only a standalone Agent syncs to a remote Hub.

The Hub reads `~/.local/share/tokonomi/tokonomi.sqlite` and `~/.config/tokonomi/config.json`, the same store and config that `local` and `agent run` write to. A store created before the unified Tokonomi Store schema is refused; move it aside and Tokonomi creates a new one. Pass `--db` and `--config` to use other paths.

In a second terminal at the repository root, start Vite:

```sh
cd web
pnpm install --frozen-lockfile
pnpm run dev
```

Open [http://localhost:5173](http://localhost:5173). Keep both terminals running. Vite serves the dashboard and forwards API requests to the Hub on port 7742. Frontend edits reload in Vite. After a Rust server edit, stop the Hub with `Ctrl+C` and rerun the Hub command in the first terminal.

From `web/`, run `pnpm test` for the web test suite. To embed the dashboard in the Hub binary, run `pnpm run build` in `web/`, then run `cargo build -p tokonomi-cli` from the repository root.

## License

[MIT](LICENSE)
