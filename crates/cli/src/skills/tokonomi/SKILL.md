---
name: tokonomi
description: Answer questions about local AI coding token usage, model or tool comparisons, subagent activity, usage spikes and estimated costs or reported charges using the Tokonomi CLI.
---

Run `tokonomi local --help` to check the installed options. If the CLI is missing, offer the [setup guide](https://tokonomi.sh/docs). The `agent` command manages sync to a Hub.

Start with `tokonomi local --no-scan --json`. Add the requested date range and group by day to locate a spike, then by tool or model to compare contributors. For a local calendar day, use explicit timestamps with the correct offsets for both boundaries. Use the report's time zone for month filters.

Report the machine-local scope and period. The working directory does not scope reports to a project. If no events matched, say so. Only omit `--no-scan` when the user authorizes refreshing from configured logs.

For the largest groups by token count, add `--top N` to the JSON report. Totals still include omitted groups. Use the full report when ranking by cost.

Parse stdout only on success. Rank rows by the requested metric, using integer nanodollars for estimated cost. Flag missing prices and fallback estimates. Keep tool-reported charges separate from API estimates. Return aggregates and leave logs, traces, credentials and Hub settings alone.
