# Use Tokonomi from a coding agent

[Install Tokonomi](../README.md#install-tokonomi) where the agent runs and make sure its shell can find `tokonomi`. Copy the section below into your project's `AGENTS.md` alongside its existing instructions. No Tokonomi checkout or running Hub is required.

Try asking “Which model used the most tokens on this machine in June 2026? Was any usage unpriced?”

## Tokonomi usage reports

When asked about local AI usage or cost, check the installed options with `tokonomi local --help`. Use `local` for reports. The `agent` command manages collection and sync to a Hub.

Start with stored usage. Adapt the dates to the question.

```sh
tokonomi local --no-scan --json --by model --month 2026-06
tokonomi local --no-scan --json --by day --since 2026-06-01 --until 2026-06-07
```

- Use `--by tool` to compare tools or `--by subagent` to compare main and subagent activity. Reports cover local usage across projects, even when run inside a repository.
- `--month` and day groups use the report's `time_zone`. Date-only `--since` and `--until` include both dates in UTC, so the first and last local days may be partial.
- `--no-scan` skips log collection. Tokonomi can still initialize config and storage and fetch pricing updates. If `total_events` is zero, say no stored events matched. If the user authorizes scanning configured logs for fresh data, rerun without `--no-scan`. Report filters do not limit what gets scanned.
- Parse stdout as JSON only on success. Use `total_token_count` for the overall count. To find the largest contributor, compare `breakdowns[].total_tokens` and name the corresponding `key`.
- Label `total_cost_usd` as an API estimate. Check `pricing_status` and flag any `unpriced_events` and `unpriced_models`. Report `actual_spend_usd` separately as tool-reported charges. A null value means unavailable. Never add the two amounts.
- Return aggregates only. Leave raw logs, traces, credentials and Hub settings alone.
