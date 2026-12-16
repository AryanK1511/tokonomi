# Tokonomi

Tokonomi is a self-hosted dashboard for AI coding activity. Find a spike in tokens or API-equivalent value, see which sessions contributed, then open the captured conversation. The dashboard reads activity from your machines. You keep working in your coding tools.

The [integration catalog](crates/integrations/src/README.md#supported-inputs) lists supported logs, including Claude Code, Codex, Antigravity, OpenCode and Gemini CLI. You can also map your own JSONL records. V1 reads local files on the Hub and enrolled remote machines. A managed cloud session with no supported local log is outside its view. No provider login is required.

## Start the dashboard

On macOS, install the latest release candidate with [Homebrew](https://brew.sh/). See [Getting started](https://tokonomi.sh/docs) for Linux and Windows.

```sh
brew install aryank1511/tap/tokonomi-rc
tokonomi --version
tokonomi hub serve --no-scan
```

Open [the dashboard](http://127.0.0.1:7742), create your account with the Setup Code from the terminal and review your [collection settings](#control-local-data-and-sync). Stop the Hub with Ctrl+C and run `tokonomi hub serve` to start collecting. Update the candidate with `brew update` and `brew upgrade tokonomi-rc`.

### Run from source

Install [Rust via rustup](https://rustup.rs/), Node.js 22 or newer, pnpm 12.28.0, [just](https://just.systems/) and curl. Run the following from the repository root.

**Collection is on by default.** The Hub imports existing usage and captures traces for Claude Code, Codex and Antigravity. Tokonomi preserves transcript content, including any secrets in prompts, replies, code and tool output. Enrolled Agents can sync those secrets to the Hub. To choose sources or disable traces first, start with `just dev --no-scan`, save your choices in **Settings**, then stop the Hub with Ctrl+C.

```sh
just dev
```

This installs web dependencies, builds the UI and runs `tokonomi hub serve`. Open [http://127.0.0.1:7742](http://127.0.0.1:7742). On first launch, enter the Setup Code printed in the Hub terminal and create the Hub Owner account. The code expires after 15 minutes. For a replacement or a service installation, run `tokonomi hub setup-code` in a terminal on the Hub host. From a source checkout, use `just hub setup-code`.

The Hub watches for new activity on this computer. It needs no separate Agent here. Press Ctrl+C to stop it. If you forget your password, run `tokonomi hub reset-password` on the Hub host. This signs out all browsers.

### Investigate a spike

1. **Overview** opens on the last 30 days. Choose tokens or API-equivalent value, then click a bar or focus it and press Enter. Drag across the chart to zoom.
2. **Contributing sessions** ranks the sessions behind that interval, including usage from their subagents. Open a row for the full session, its timeline and any available transcript. Go back to return to the selected point.
3. **Sessions** searches session details and indexed transcript content, including tool calls and captured output. Expand a match to open the relevant turn. **Analytics**, **Projects** and **Machines** let you compare activity under the same filters.

### Read the cost figures

| Measure | What it tells you |
| --- | --- |
| Tokens | All recorded tokens in the selected range, including usage with missing prices or charges. |
| API-equivalent value | An estimate of what those tokens would cost at model rates. Missing rates make the estimate partial or unavailable. |
| Reported charges | The sum of charges recorded by the tools. This appears only when a tool reports a charge, including zero. |

Choose **This month** or **This year** on Overview to see totals to date. Filter by tool or project to narrow the same period. Reported charges can cover only part of your usage.

The Hub and local CLI periodically fetch public rates from LiteLLM and `models.dev` using curl. They can reuse cached rates offline. Review model aliases and rate overrides in **Settings → Pricing**.

## Control local data and sync

Tokonomi creates [`~/.config/tokonomi/config.json`](spec/config.md) on first use. By default, each machine stores usage and the search index in `~/.local/share/tokonomi/tokonomi.sqlite` and compressed traces in the adjacent `traces/` directory. Treat both as sensitive.

- **Settings → Integrations** controls which tools and folders the Hub scans locally. Disable a source or restrict its folders to prevent local collection. Configure remote source paths on each remote machine.
- **Settings → Privacy & Storage** controls trace capture, retention and sync. Local traces are kept indefinitely by default. A retention limit applies to local traces, including any awaiting upload. Deleting a stored trace preserves session totals and leaves the original tool log alone.
- Project exclusions use the stored project name. For example, `github.com/org/private` matches the project and its descendants. `capture.exclude_projects` blocks local trace capture and both kinds of upload. Local usage metadata remains visible. `capture.exclude_trace_projects` lets usage sync while excluding traces. An unknown project cannot match an exclusion.
- Only an enrolled standalone Agent uploads to another Hub. **Both usage and trace sync are enabled by default, including eligible history from before enrollment.** Review `sync.usage` and `sync.traces` on the remote machine before running its Agent. The Hub can further restrict uploads through its logging settings. Changing policy leaves stored history intact.

### Add a remote machine

1. Sign in as the Hub Owner. For remote access, set **Settings → General → Hub URL** to a reachable HTTPS origin, restart the Hub and direct that origin to `127.0.0.1:7742` on the Hub host. The Hub listens on loopback for HTTPS deployments. Allow Agent requests to reach `/api/v1/agent/` with their authentication headers intact.
2. [Install Tokonomi](https://tokonomi.sh/docs) on the remote machine and check `tokonomi --version`. For a source build, run `cargo build -p tokonomi-cli --no-default-features` and use `./target/debug/tokonomi` in place of `tokonomi`.
3. Choose **Machines → Add machine** on the Hub. Check the destination and run the displayed `tokonomi agent enroll` command on the remote machine. Keep it private. The one-time token expires in 15 minutes.
4. Run `tokonomi agent run --once`, check `tokonomi agent status` and confirm the machine appears in **Machines**. Use `tokonomi agent run` to keep watching. You can revoke or re-enroll the machine from the same page.

For a background service on macOS or Linux, stop the corresponding foreground process first. Use `tokonomi hub install-service` on the Hub host or `tokonomi agent install-service` on the remote machine. A dedicated Hub can use `--no-scan` or set `hub.local_collection` to `false`.

## Develop locally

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

### Verify changes

```sh
just verify
just web-test
pnpm -C web typecheck
```

The Rust gate checks formatting, Clippy, tests and spec links. It uses a temporary home for tests and falls back to `cargo test` when Cargo Nextest is absent. `just web-test` installs web dependencies before running the tests. See [product context](docs/context.md), the [glossary](GLOSSARY.md) and the [specs](spec/) for the design and expected behavior.

## License

[MIT](LICENSE)
