# Tokonomi for macOS

See local usage on your desktop or in Notification Centre. The small widget lists tools and their estimated value or token counts. The medium widget adds a ring showing each tool’s share.

## Install or update

You need macOS 14 or later, Python 3.9 or later, the Tokonomi CLI, Rust 1.89 or later with Cargo, XcodeGen and full Xcode with the macOS 26 SDK or newer. Xcode packages the metadata for Edit Widget. Local builds need no developer account.

1. **Set up the prerequisites.** Skip the commands for tools you already have. Install Xcode from the Mac App Store and open it once to finish setup.

   ```sh
   brew install xcodegen rust
   brew install aryank1511/tap/tokonomi
   ```

2. **Build and open Tokonomi.** In Terminal, go to the folder containing `macos/`. If the Tokonomi window is open, quit it with Command-Q first. Run the same command for a fresh install or an update.

   ```sh
   bash macos/build.sh --install
   ```

   This installs `~/Applications/Tokonomi.app`, refreshes usage, checks for changes every five minutes and opens the app. An update saves the previous app in `~/.local/share/tokonomi-widget/previous.zip`. Your CLI installation and usage history stay in place.

3. **Add the widget.** Right-click the desktop, choose **Edit Widgets**, search for **Tokonomi** and drag either size onto the desktop. To add it to Notification Centre, click the clock in the menu bar and choose **Edit Widgets** there.

You can quit the standalone window after setup. Press Command-O in the window to open the local dashboard. The arrow and Command-O use the Hub’s configured HTTP host and port. For HTTPS behind a reverse proxy, they use the Hub’s local listener at `127.0.0.1:7742`.

To check the desktop widget, focus a window beside it, then click the wallpaper. If macOS dims widgets, the ring uses shades of one color and the amounts stay visible. You can also swipe back from a full-screen app to check the transition between Spaces.

## Change the display

Right-click a small or medium widget and choose **Edit Widget**. Choose **Today**, **Last 7 days**, **Last 30 days** or **This month**. Pick **API estimate** for USD or **Tokens** for token counts. Each choice applies only to that widget.

Under **Tools**, select one or more rows such as Claude Code and Codex. Clear the list to show all tools. The picker includes the local Hub’s built-in and custom integrations, tools advertised by active machines and historical tools, even with no recent usage. The bundled Rust helper reads the registry and local store without signing in to the Hub. Only tool IDs and names enter the catalog. Changes appear on the next report refresh. The total, ring and pricing label use only the selected tools. If none have usage in the chosen period, the widget shows no usage.

For example, set one widget to **Today** and **Tokens**. Leave a second widget on **Use App Setting** for both options to see the last 30 days in USD by default. To change the defaults, open `~/Applications/Tokonomi.app` and click **Tokonomi** at the top of the window. You can reset either option independently with **Use App Setting**. macOS decides when to redraw desktop widgets.

## What the numbers mean

The default is a USD estimate for the last 30 days. The 7- and 30-day periods are rolling windows ending at refresh time. Today and This month start at midnight in the configured reporting time zone, or the Mac’s local time zone if none is set. A dash means the tool has no price. **Partial estimate** means some usage has no price. Up to three active tools appear by name. Four or more switch to a grid of logos and amounts. Small widgets fit six tools. Medium widgets and the app fit nine. When there are more, the last slot combines the remaining tools. For example, **+11** shows the combined usage of 11 more tools. Large values use compact units. VoiceOver reads the tool name and full amount.

The helper runs `tokonomi local --no-scan`. It reads existing local usage, so set up [collection](https://tokonomi.sh/docs) if you have no data yet. The CLI can refresh its price cache. The sandboxed app and widget have read-only access to `~/.local/share/tokonomi-widget/usage.json` through a temporary file entitlement. Only the app can write display settings to the adjacent `preferences/` directory. The snapshot contains tool names, IDs, totals for all four periods, a timestamp, display settings, the local dashboard address, collection warnings and pricing status. It contains no transcripts or Hub credentials.

Both targets bundle the built-in logos from the integration registry. Tools without a bundled logo use their initials. The scheduled helper checks the database and write-ahead log for changes every five minutes. It skips unchanged snapshots and refreshes all four periods at least every 30 minutes while the Mac is awake so old events can expire.

**Collector stopped** means the local collection job is loaded but has no running process. **Check collection** means the helper could not find a managed collector or the CLI reported unresolved repairs. A Hub installed with `--no-scan` or `hub.local_collection` set to false does not count as a collector. A running managed Agent still counts. A manually started collector can also trigger this warning. **Update overdue** means the last snapshot is more than an hour old. See Machines in the dashboard for individual scan errors.

## Troubleshooting

- **Missing widget or generic icon.** Quit Tokonomi, rerun the install command and reopen Edit Widgets. The commands below should verify the signature without errors and list one extension inside `~/Applications/Tokonomi.app`.

  ```sh
  codesign --verify --deep --strict "$HOME/Applications/Tokonomi.app"
  pluginkit -m -A -D -v -i sh.tokonomi.desktop.Usage
  ```

- **Widget appears late during a full-screen swipe.** If Tokonomi pops in after the other widgets when you swipe back to the desktop, restart Notification Centre once in Terminal. Your widgets may briefly disappear while macOS reloads them.

  ```sh
  pkill -TERM -x -u "$(id -u)" NotificationCenter
  ```

  Swipe back again to check that the widgets slide in together. This worked on macOS 27.2.1.

- **Stale numbers.** Run `python3 macos/schedule.py` to refresh immediately and repair the schedule. To check the last exit code, run `launchctl print "gui/$(id -u)/sh.tokonomi.widget.refresh"`.
- **Build errors.** Run `xcrun --sdk macosx --show-sdk-version`. If Xcode is installed outside /Applications, set `DEVELOPER_DIR` to its Contents/Developer directory. The standalone Command Line Tools cannot generate the widget editor.

## Remove the widget

Remove the widget from the desktop or Notification Centre, quit Tokonomi and stop the refresh job.

```sh
job="$HOME/Library/LaunchAgents/sh.tokonomi.widget.refresh.plist"
launchctl bootout "gui/$(id -u)" "$job"
rm -f "$job"
```

Move `~/Applications/Tokonomi.app` to the Trash. You can also remove the snapshot and previous app archive in `~/.local/share/tokonomi-widget/`. The CLI and its database are separate.

## Build and share

Run `bash macos/build.sh` without `--install` to build and register a fresh copy without scheduling a job. It refuses to overwrite an existing app. Both build paths use the dashboard’s gate logo and the `_NSExtensionMain` entry point for WidgetKit.

The installer builds and signs the catalog helper. Run it once to populate the shared snapshot before testing a standalone Xcode build. For Xcode development, run `cd macos && xcodegen generate && open Tokonomi.xcodeproj` with XcodeGen installed. Build the Tokonomi scheme for My Mac. Check both sizes under Timeline in [WidgetKit Simulator](https://developer.apple.com/documentation/widgetkit/debugging-widgets). The Info tab shows the active extension path. Regenerating the project discards local signing changes.

From the repository root, package the committed source for another Mac with the following command. Unzip it and follow **Install or update** above.

```sh
git archive --format=zip --prefix=Tokonomi-widget/ -o Tokonomi-widget.zip HEAD \
  LICENSE macos web/public/favicon.svg website/public/tools crates/integrations/src/LOGOS.md
```

The ZIP contains source code. Local builds use ad hoc signing. See the [maintainer release checklist](DISTRIBUTION.md) for packaging, signing, notarization and the proposed Homebrew cask. The current Homebrew formula installs the CLI only.
