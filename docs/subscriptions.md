# Subscriptions

Open **Subscriptions** in the sidebar to compare Codex and Claude Code. The page shows
the latest five-hour and weekly readings for each profile in the dashboard time zone.
Select **5 hours** or **7 days** under **Peak usage by reset**, then hover, tap or
focus a bar to see its percentage and reset time.

![Subscriptions on desktop with synthetic readings](images/subscriptions.png)

[View the mobile layout with weekly history](images/subscriptions-mobile.png)

## Read the saved report from the CLI

Use `tokonomi query subscriptions --json` with a Hub query token. Both `analytics`
and `analytics+traces` can read this report. It never scans files, configures tracking
or prompts Claude. Use `--limit` and `--offset` to page through the windows. The
default page contains up to 100 cycles. The response includes `total`, `returned`
and `truncated`. Observation and reset times use Unix seconds. A past reset time
identifies an expired window, even when its historical percentage is nonzero.

## Where the numbers come from

| Source | Reported field | Example |
| --- | --- | --- |
| Codex session log | `token_count` event, `rate_limits.primary` or `secondary`, `used_percent` | 62 becomes 62% |
| Claude Code status line | `rate_limits.five_hour` or `seven_day`, `used_percentage` | 41 becomes 41% |
| Claude on-demand refresh | `rate_limit_event`, `rate_limit_info.unifiedWindows`, `utilization` | 0.41 becomes 41% |

Codex readings describe the Codex allowance associated with a ChatGPT plan. They do
not measure every ChatGPT feature. The scanner imports available historical events.
Claude history starts at the first successful reading. Either Claude method can
reflect activity on the same subscription in Desktop.

## How the charts are calculated

- Tokonomi stores each reading as basis points. For example, 41.25% is 4,125 basis
  points. Dividing by 100 gives the displayed percentage. Token counts, prices and
  dashboard activity filters play no part in this calculation.
- The ring shows the most recent reading for the tool, profile and window duration.
  Zero is a valid measurement. After its reset time the ring waits for a new reading.
  A missing window stays empty.
- Each bar represents one observed reset time. It shows the highest reading for that
  tool, profile, duration and reset time across machines. If two machines report 35%
  then 32% for the same window, the ring shows 32% and the bar shows 35%.
- Each chart shows up to 30 observed windows, oldest on the left. Bars are equally
  spaced even when some windows had no samples. The open window can still change.
  Peaks between observations may be missed. The chart does not interpolate them.
- **Reload readings** and the automatic 30-second check only fetch saved readings
  from the Hub. Neither action starts Claude Code. A profile selector changes the view,
  while the CLI uses the recording profile on the computer where it runs.

## Refresh Claude on demand

Install the native Claude Code CLI and sign in with the same subscription as Claude Desktop.
Run the following on the computer
with your Claude login (add `--config <path>` for a custom Tokonomi config).

```sh
tokonomi integrations claude refresh
```

Each refresh sends a short "Reply OK" request to Haiku and uses some of your allowance.
It runs in an empty temporary directory with tools and session persistence disabled.
Tokonomi reads the available five-hour and weekly windows from Claude Code's streamed
`rate_limit_event` and saves them under the active Claude profile. It does not install
or run a status line. Desktop alone cannot provide this reading. If the CLI version or
subscription does not provide current windows, previous readings stay in place.

## Optional passive tracking

To collect after ordinary Claude Code terminal responses, put `tokonomi` on your PATH and run:

```sh
tokonomi integrations claude status
tokonomi integrations claude enable-usage
```

On a loopback HTTP Hub using the default configuration and local collection, you can also open
**Settings > Integrations > Claude Code > Set up Claude Code plan tracking** and select **Enable on this Hub**
if Claude's settings directory exists and no user status line is configured. This changes the Hub
user's settings. Use the CLI for other machines or a Hub running under a different user.

The setup command adds a [Claude Code status line](https://code.claude.com/docs/en/statusline)
to the user settings under `CLAUDE_CONFIG_DIR` or `~/.claude`. Use `--config <path>` for a custom
Tokonomi configuration. The collector and the Hub or Agent must use the same database.
After an eligible API response, Claude Code supplies the percentage and reset time for each
available window. The collector records these fields, observation time, tool and numeric profile.
It also records when it last ran and whether any limits were present. Claude history starts
with the first reading. Desktop activity can count toward a shared allowance, but Desktop Chat
and Cowork alone do not run the terminal status line.

Existing status lines are left alone by default. For a simple command, opt into
`tokonomi integrations claude enable-usage --chain` to pipe the original input through
`tokonomi claude-statusline --forward` to your command. It still gets the input if storage fails.
Keep Tokonomi on PATH. For a complex script, pass a copy of its JSON input to
`tokonomi claude-statusline` and discard the output instead. Run
`tokonomi integrations claude disable-usage` before uninstalling to remove the integration
or restore the original command. History stays in the database.

## Multiple accounts and computers

Profile 0 is local only. Before switching accounts, choose a separate number (1 through 99) for
each account and tool. Tokonomi cannot infer an account change from a percentage. Selection applies
to observations from that time forward. Use the same number on machines sharing the same account.
Choose a profile on Subscriptions to compare its readings. Percentages are never added together.

```sh
tokonomi integrations profile claude_code 1
tokonomi integrations profile codex 2
# On an enrolled Agent, explicitly share future readings for this profile
tokonomi integrations profile claude_code 1 --sync
```

Repeat without `--sync` to turn off sharing. Sharing requires a compatible Hub, enabled usage sync,
an allowed tool and no project exclusions, because these readings cover the whole account.
An Agent sends only the measurement fields and numeric profile. Use unique numbers across the
Hub for unrelated accounts. Only the selected sharing profile uploads its queued readings.
Selecting it again with sharing enabled resumes outstanding uploads.
