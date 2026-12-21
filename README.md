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

### Compare plan usage

**Overview → Plan usage** shows five-hour and seven-day percentages reported on the Hub machine.
Codex imports readings from available local session logs, including older logs that contain rate limits.
These readings describe the Codex allowance on a ChatGPT plan. API-equivalent dollar values are calculated separately.

For Claude Code, merge this field into your Claude Code settings on the Hub machine if you have no existing status line.

```json
{
  "statusLine": {
    "type": "command",
    "command": "tokonomi claude-statusline"
  }
}
```

If you already use a status line, have its script pass a copy of the input JSON to
`tokonomi claude-statusline` and discard the command's output. Use `--config <path>` if you
use a custom Tokonomi config. Both commands must use the same database. The command displays
the percentages and saves only the tool, window duration, percentage, observation and reset times.
It skips disabled Claude Code sources. Claude history begins with the first reported reading.

**View history** shows the peak observed in each of the last 30 reported windows per tool.
A window can reset between readings. After reset the meter waits for a new observation.
Readings assume one account per tool, ignore activity filters and stay local to the Hub.
Remote Agents do not send these readings.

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

## Contributing

See the [contributing guide](CONTRIBUTING.md) to run Tokonomi from source, report a bug or open a pull request. Please follow our [code of conduct](CODE_OF_CONDUCT.md).

## License

Tokonomi is licensed under the [MIT License](LICENSE).
