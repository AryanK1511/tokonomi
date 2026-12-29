# Optional macOS companion

The companion displays local **Tool** usage in a SwiftUI window and small and medium WidgetKit widgets. It reads the [local CLI report](collection.md) independently of the browser dashboard. WidgetKit controls when desktop widgets redraw.

## Installation

- `R-MAC-1` [golden, negative]: When the user runs `bash macos/build.sh --install`, the installer shall verify the app and extension before replacing an existing Tokonomi companion, back up the previous app on update, register the widget, refresh usage and maintain one per-user refresh job.
- `R-MAC-2` [negative]: The companion’s installation, update and removal shall leave the CLI installation and usage history intact and shall not enable automatic software upgrades.

Local builds use ad hoc signing. Public Developer ID signing, notarization and publication belong to the upstream maintainer and are separate from [CLI releases](release.md).

## Display and navigation

- `R-MAC-3` [golden]: The app shall default to the last 30 days and estimated USD **API-Equivalent Value**. Each small or medium widget shall follow the app by default and allow independent period and measure overrides through Edit Widget without changing the app or other widgets. Each widget shall allow multiple **Tools** in Edit Widget. An empty selection shall include all tools. The picker shall include the local registry’s built-in and custom tools, advertised tools from non-revoked machines and historical tools, regardless of the selected period. Only tool IDs and names shall be copied from the catalog.
- `R-MAC-4` [golden]: When refreshing at time T, the helper shall include events through T and strictly after T minus 168 or 720 hours for the rolling periods. Today and This month shall start at the corresponding midnight in the reporting time zone or the Mac’s local zone when unset.
- `R-MAC-5` [golden, negative]: The companion shall filter by selected **Tools** before calculating totals, shares, pricing status and rankings. When no selected tool has usage, the widget shall show an empty state. The companion shall rank **Tools** by the selected measure, use the same totals for the breakdown and ring, label partial estimates and show a dash for unavailable prices. For up to three tools the companion shall show named rows. For four or more it shall show logos and amounts with accessible names, using up to six slots on small widgets and nine on medium widgets and in the app. When the tool count exceeds capacity, the last slot shall show the remaining count and combined amount.
- `R-MAC-6` [golden, negative]: When the user clicks the dashboard arrow or presses Command-O, the app shall open only the loopback HTTP listener specified by [R-CFG-7](config.md), including the configured port and the local listener for an HTTPS proxy.

## Privacy and refresh

- `R-MAC-7` [golden, negative]: The helper shall use `tokonomi local --no-scan --json --by tool` and atomically publish a user-private snapshot containing only tool identifiers and names, aggregate values for all four periods, pricing status, display choices, refresh time, collection warning and local dashboard address. It shall exclude **Traces**, credentials and session identifiers.
- `R-MAC-8` [negative]: The sandboxed app and widget shall have read-only access to the snapshot. Of these two, only the app shall have write access to the display preferences.
- `R-MAC-9` [golden]: The per-user job shall check every five minutes and on preference changes, check the database, write-ahead log, configuration, display choices and collection status for changes, and skip redundant reports. The first check at a snapshot age of 30 minutes or more shall recompute usage even without changes. Today and This month shall also refresh on the first check after each calendar period starts regardless of the app selection.
- `R-MAC-10` [negative]: If reporting fails, then the helper shall retain the last good snapshot. The companion shall display Update overdue for snapshots older than one hour.

## Collection health

- `R-MAC-11` [golden, negative]: When checking managed collectors, the helper shall count a running **Agent** or a running **Hub** with local collection enabled. A **Hub** with `--no-scan` or disabled local collection shall not count under [R-HUB-10](hub.md).
- `R-MAC-12` [golden, negative]: When a successful service check finds no running collector, the helper shall report Collector stopped for a loaded but stopped collector and Check collection if no eligible job is loaded. Unresolved repairs shall trigger Check collection even if a collector is running.
