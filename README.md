# Tokonomi

## Setting up your local development environment

### Start the Hub

Install [Rust via rustup](https://rustup.rs/), Node.js 22 or newer, pnpm 12.28.0 and [just](https://just.systems/). On macOS with Homebrew, you can install the web tools and task runner with `brew install node pnpm just`. The repo pins the Rust toolchain and pnpm version.

From the repository root, run `just dev`. Once Cargo starts the Hub, open [http://127.0.0.1:7742](http://127.0.0.1:7742). Press `Ctrl+C` to stop it.

This installs web dependencies, builds the UI, and starts `tokonomi hub serve`. The Hub scans and watches local logs by default, including trace capture. You don't need a separate Agent on this machine. Use `just dev --no-scan` to serve existing data without collecting more, or `just hub-scratch` to try the UI with an empty temporary store.

### Edit and reload

- **Frontend** — Keep the Hub running and run `just web-dev` in a second terminal. Open [http://localhost:5173](http://localhost:5173) for live reload. Vite proxies API requests to the Hub on port 7742.
- **Rust** — Stop the Hub and run `just hub serve` to rebuild Rust and reuse the built UI. Run `just dev` again to include frontend changes.
- **Settings** — The Hub creates `~/.config/tokonomi/config.json` and uses `~/.local/share/tokonomi/tokonomi.sqlite` by default. Changes to sources, watcher settings and capture policy apply on the next scan. Restart the Hub after changing `db_path` or `hub.local_collection`. Command-line flags take precedence.

For a background service, use `tokonomi hub install-service` with optional `--no-scan`. Stop the foreground Hub first so the service can use the same port. Only a standalone Agent syncs to a remote Hub.

### Development shortcuts

Run `just` from the repo root to list the recipes.

| Command | What it does |
| --- | --- |
| `just local --by model` | Scan your local tool logs and report usage by model. |
| `just agent --once` | Run one collection pass. Omit `--once` to keep watching. |
| `just hub serve` | Start the Hub and collect local logs. Add `--no-scan` to serve existing data only. |
| `just hub-scratch` | Start an empty Hub. Its temporary database and config are removed when it stops. |
| `just web-dev` | Start Vite with live reload in a second terminal. |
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

Run these checks from the repo root. Both `just verify` and `just test` use a temporary home so Rust tests cannot read your personal Tokonomi config.

```sh
just verify
just web-test
pnpm -C web typecheck
```

The Rust gate checks formatting, Clippy, tests and spec links. It uses Cargo Nextest when installed (`brew install cargo-nextest`) and falls back to `cargo test`. `just web-test` installs the web dependencies before running the tests.

## License

[MIT](LICENSE)
