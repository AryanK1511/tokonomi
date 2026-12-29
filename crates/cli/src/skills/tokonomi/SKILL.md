---
name: tokonomi
description: Use the Tokonomi CLI to check Codex and Claude Code subscription limits, explain AI coding usage spikes, compare projects, machines, tools, models and subagents, and distinguish estimated costs from reported charges. Supports a configured Hub and local reports.
---

## Choose the scope

For a question about this machine only, go straight to the local report. Otherwise try the relevant read-only `tokonomi query` command with `--json`. Let the CLI resolve its existing Hub connection. Never inspect or print credentials, change settings, issue tokens or retrieve traces for usage reports.

Parse stdout only on success. An empty Hub result means no matches. If the Hub is unconfigured or unavailable, explain why and use a **local-only** report when it can answer the question. If the user needs other machines, a specific Hub project or a Hub-only metric, explain the gap instead of substituting local totals. Report access denials without retrying with different credentials. Correct invalid arguments using CLI help. If the CLI is missing, offer the [setup guide](https://tokonomi.sh/docs).

## Investigate a Hub spike

For example, to find the busiest day in the last week and identify the projects responsible:

1. Run `tokonomi query usage --by day --range 7d --json`. Rank the rows by the requested metric.
2. For the peak day, run `tokonomi query usage --by project --since YYYY-MM-DD --until YYYY-MM-DD --json` with both dates set to that day in the reporting time zone. Use `--by machine`, `--by tool` or `--by model` for other comparisons.
3. Narrow `tokonomi query sessions` to the same period and project key if the user asks which sessions contributed. Use `tokonomi query billing` for pricing coverage and reported charges.

Keep filters and time zone consistent. Check `tokonomi query --help` for supported options. When `truncated` is true, advance `--offset` by the returned row count until complete before ranking. Count the report totals once across pages.

## Check subscription limits

Use `tokonomi query subscriptions --json` to read saved Hub readings. Never run `tokonomi integrations claude refresh` for a report. It sends a request that consumes plan allowance. Local token counts cannot tell you how much allowance remains.

For each tool, profile and window (300 or 10080 minutes), take the latest observation. Compare `resets` with the current Unix time in seconds. If the window expired or has no reading, say the current value is unavailable. Divide `used_bps` by 100 for percent used and subtract that result from 100 for percent remaining. Report the reset time. Use `peak_bps` for historical peaks only. Never sum percentages across machines or profiles.

## Report local activity

Check `tokonomi local --help`, then use `tokonomi local --no-scan --json` with the requested dates and grouping. This covers stored events across projects on this machine, regardless of the working directory. The CLI can initialize storage and refresh pricing even with `--no-scan`. Only rescan configured logs with permission. Date-only bounds include both UTC dates. Use explicit timestamps with the correct offsets for a local calendar day.

Group with `--by day`, `--by tool`, `--by model` or `--by subagent`. Use `--top N` for the largest token groups. Totals still include omitted groups. Use the full breakdown for cost rankings.

## Explain the result

State the scope, period and time zone. Rank estimated costs using integer nanodollars. Flag missing prices, partial totals and fallback estimates. Keep reported charges separate from API-equivalent value. Distinguish no matches from zero usage.
