# Tokonomi for macOS

Build locally on macOS 14 or newer with Swift command line tools, Python 3 and Tokonomi on PATH. Run from the repository root.

    bash macos/build.sh
    app="$HOME/Applications/Tokonomi.app"
    python3 "$app/Contents/Resources/refresh.py" "$(command -v tokonomi)"
    open "$app"

Open Tokonomi for a compact window with a dashboard link. Widget gallery discovery is still under investigation. The small size lists the three highest tool estimates. Medium also shows every tool in a ring. The total includes all tools and excludes unpriced usage. The date range starts 29 calendar days before today and includes today. CLI reporting boundaries can differ from a rolling Hub window.

Run the refresh command again to update the snapshot, or schedule it with launchd. The helper runs the local CLI without scanning and shares only aggregate values, names, logos, a timestamp and a partial flag. No dashboard credentials are needed. The CLI can refresh its normal price cache.

The default ad hoc signature is for local development. The sandboxed widget requests read-only access to the single snapshot at ~/.local/share/tokonomi-widget/usage.json via a temporary file entitlement. For signed builds set IDENTITY to a signing identity. Remove the app before rebuilding.

For automatic refresh run `python3 macos/schedule.py` once. To stop it, run
`launchctl bootout gui/$(id -u) ~/Library/LaunchAgents/sh.tokonomi.widget.refresh.plist`
and remove that plist.
