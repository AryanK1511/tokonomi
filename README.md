# Tokonomi

## Setting up your local development environment

### Prerequisites

- [rustup](https://rustup.rs/) manages Rust and Cargo. This repo's [toolchain file](rust-toolchain.toml) selects stable Rust and includes rustfmt and Clippy.
- [Cargo Nextest](https://nexte.st/docs/installation/pre-built-binaries/) is the test runner used by the verification script. With Homebrew, install it using `brew install cargo-nextest`.
- Node.js and pnpm 12.28.0 are used for the web UI.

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

After a Rust edit, rebuild before running the executable again, or use `cargo run` to build and run in one step. For a quick compiler check while editing the Local Store, run `cargo check -p tokonomi-store`. Think of it like `tsc --noEmit`. It checks the code for compiler errors without producing the final executable or running tests.

### Run the tests

From the repository root, run all Rust tests with Nextest:

```sh
cargo nextest run --workspace
```

Use `cargo nextest run -p tokonomi-store` to run just the Local Store tests. You can also use Rust's built-in runner with `cargo test --workspace` or `cargo test -p tokonomi-store`.

Run the full Rust verification gate before submitting a change:

```sh
scripts/hooks/verify.sh
```

The gate checks formatting, runs Clippy and the Rust tests, and verifies links between spec requirements and tests. It uses `cargo test` when Nextest is unavailable.

### Run the dashboard locally

In one terminal at the repository root, start the Hub with a scratch database and config:

```sh
hub_dev_dir=$(mktemp -d)
cargo run -p tokonomi-cli -- hub serve --db "$hub_dev_dir/hub.sqlite" --config "$hub_dev_dir/hub.json"
```

To serve the dashboard over your own machine's data instead, run `cargo run -p tokonomi-cli -- dashboard`. It reads `~/.local/share/tokonomi/tokonomi.sqlite` and `~/.config/tokonomi/config.json`, the same store and config that `local` and `agent run` write to. The first run upgrades an existing store to the unified schema. Pass `--db` and `--config` to use other paths.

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
