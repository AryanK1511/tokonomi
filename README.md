[![Tokonomi demo showing a 1.2M token spike on June 24 and the Claude Code, Codex and Antigravity sessions behind it](docs/assets/tokonomi.jpg)](https://tokonomi.sh/#demo)

<p align="center">
  <a href="https://tokonomi.sh/#demo"><strong>Try the demo</strong></a> ·
  <a href="https://tokonomi.sh/docs">Docs</a> ·
  <a href="https://tokonomi.sh/docs/integrations">Integrations</a>
</p>

**Tokonomi tracks token usage and costs across your AI coding agents.** It reads local logs from Claude Code, Codex, Gemini CLI, OpenCode and more so you can compare projects, sessions and machines in one self-hosted dashboard.

- **Investigate a spike.** Select a bar on the chart to see which sessions drove the increase.
- **Compare costs.** See API estimates alongside the charges your tools report.
- **Find a conversation.** Search captured traces for an error message and jump to the matching turn.

## Install Tokonomi

Run the command for your operating system and follow any PATH instructions from the installer.

**macOS** · Homebrew

```sh
brew install aryank1511/tap/tokonomi
```

**Linux** · Requires curl, Python 3 and OpenSSL

```sh
curl -fsSL https://raw.githubusercontent.com/AryanK1511/tokonomi/main/install.sh | sh
```

**Windows** · PowerShell on x64

```powershell
irm https://raw.githubusercontent.com/AryanK1511/tokonomi/main/install.ps1 | iex
```

## Quick start

Run one **Hub** to host the dashboard and collect activity on that computer. If you work on other machines, run an **Agent** on each one to sync its activity to the Hub.

### On the Hub machine

Start with local collection paused so you can choose what to capture.

```sh
tokonomi hub serve --no-scan
```

1. Open [127.0.0.1:7742](http://127.0.0.1:7742) and enter the Setup Code from your terminal to create your account.
2. Choose your tools in **Settings → Integrations**. Review **Privacy & Storage** before scanning. Trace capture is on by default and can save secrets from conversations and tool output.
3. Stop the Hub with Ctrl+C, then restart it with collection enabled.

```sh
tokonomi hub serve
```

If you only use one machine, you're done. Open **Overview** to [explore your usage](https://tokonomi.sh/docs/usage).

### Query local usage

Which three models used the most tokens on this machine in January?

```sh
tokonomi local --no-scan --month 2026-01 --by model --json --top 3
```

`--no-scan` uses previously collected local usage. Omit it to scan configured sources first. Group by `tool`, `model`, `subagent` or `day`. With `--top N`, the CLI returns one line of JSON ranked by token count, breaking ties by group key. Only `breakdowns` is limited. Totals, reported charges and pricing warnings cover all matching events. `omitted_groups` counts the remaining groups. Omit `--top` for the full report.

### Query a Hub read-only (`tokonomi query`)

Give coding agents or scripts read-only access to the same cross-machine reports shown in the dashboard without opening SQLite or granting administrative privileges.

**1. Create a scoped query token on the Hub host** (`analytics` by default; pass `--traces` only if transcript search and retrieval should be allowed):

```sh
tokonomi hub query-token create --label "coding-agent"
# Add --traces to allow `tokonomi query traces`:
tokonomi hub query-token create --label "trace-reader" --traces
```

List or revoke tokens at any time with `tokonomi hub query-token list` and `tokonomi hub query-token revoke <token_id>`.

**2. Local Hub example** (loopback `http://` is allowed automatically):

```sh
tokonomi query auth set http://127.0.0.1:7742 --token tkq_...

tokonomi query overview --range 7d --time-zone America/New_York --json
tokonomi query usage --by project --range 7d --limit 10 --json
tokonomi query sessions --tool codex --measure cost --json
tokonomi query session <machine_id> <session_id> --json
tokonomi query billing --range 30d --json
tokonomi query machines --json
tokonomi query progress --json
tokonomi query subscriptions --json
tokonomi query integrations --json
tokonomi query traces --search "authentication" --json
tokonomi query traces <machine_id> <session_id> --json
```

**3. Remote Hub behind an HTTPS reverse proxy** (credentials are stored with mode `0600` and bound to their configured Hub origin; pass `--token` or `TOKONOMI_QUERY_TOKEN` when targeting another Hub explicitly):

```sh
tokonomi query auth set https://tokonomi.example.com --token tkq_...
tokonomi query overview --range 30d --json

# Or target a Hub mounted under a proxy subpath without overwriting stored credentials:
TOKONOMI_QUERY_TOKEN=tkq_... tokonomi query usage --hub https://ops.example.com/tokonomi --by machine --json
```

### Compare subscription usage

Open **Subscriptions** for five-hour and weekly usage, reset times and peak history.
Codex imports readings from local session logs. `tokonomi integrations claude refresh` sends a short Haiku
request using your signed-in Claude Code subscription. Passive tracking is optional.

See [Subscriptions](docs/subscriptions.md) for the data sources, calculations, setup,
status line compatibility and multi-machine profiles.

### Add a remote machine (optional)

**On the Hub**, [set up a reachable HTTPS URL](https://tokonomi.sh/docs/machines) and restart the Hub. Open **Machines → Add machine** and copy the enrollment command. Keep it private. The one-time token expires in 15 minutes.

**On the remote machine**, [install Tokonomi](#install-tokonomi) and run the `tokonomi agent enroll` command you copied. By default, the Agent uploads usage and conversation traces, including eligible history. To sync usage alone, [set `sync.traces` to `false`](https://tokonomi.sh/docs/machines#review-sync-before-running) before the first run.

Run one sync and check its status.

```sh
tokonomi agent run --once
tokonomi agent status
```

Confirm the machine appears under **Machines** on the Hub. To keep syncing, leave this running on the remote machine.

```sh
tokonomi agent run
```

## Ask a coding agent about usage

Install the [Tokonomi skill](crates/cli/src/skills/tokonomi/SKILL.md) once for your user. Choose Codex, Claude Code or Cursor at the prompt, or pass tool names directly.

```sh
tokonomi skill install
```

For example, `tokonomi skill install codex claude` installs for both tools across projects. The installer works offline and leaves existing skills and project files untouched. Restart your coding tool if needed, then ask "Which model used the most tokens on this machine last month?"

The skill uses your configured read-only Hub connection for questions like “Which projects drove last week's spike across my machines?” It uses stored local data for questions about this machine or when the Hub is unavailable and local data is sufficient. It labels the scope of each answer.

Run `tokonomi query --help` for Hub reports or `tokonomi local --help` for local examples and JSON fields.

## Contributing

See the [contributing guide](CONTRIBUTING.md) to run Tokonomi from source, report a bug or open a pull request. Please follow our [code of conduct](CODE_OF_CONDUCT.md).

## License

Tokonomi is licensed under the [MIT License](LICENSE).
