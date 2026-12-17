# Tokonomi for macOS

## Install the app and widget

Use Swift command line tools with the macOS 26 SDK or newer. The app runs on macOS 14 or newer. Install Python 3 and put Tokonomi on PATH. If you have an older build, quit Tokonomi and move it out of Applications first. Run from the repository root.

    bash macos/build.sh
    app="$HOME/Applications/Tokonomi.app"
    python3 "$app/Contents/Resources/refresh.py" "$(command -v tokonomi)"
    open "$app"

Right-click the desktop, choose **Edit Widgets**, search for **Tokonomi** and drag the small or medium widget onto the desktop. The standalone window opens separately. Press Command-O there to open the dashboard.

Small and medium layouts show up to three tools. With more tools, they show the leading two and combine the rest as Other. The medium layout also shows each share in a ring. The total includes all tools and excludes unpriced usage. The date range starts 29 calendar days before today and includes today. CLI reporting boundaries can differ from a rolling Hub window.

Run the refresh command again to update the snapshot, or schedule it with launchd. The helper runs the local CLI without scanning and shares only aggregate values, names, logos, a timestamp and a partial flag. No dashboard credentials are needed. The CLI can refresh its normal price cache.

The default ad hoc signature is for local development. Both sandboxed targets request read-only access to the single snapshot at ~/.local/share/tokonomi-widget/usage.json via a temporary file entitlement. Local testing used ad hoc signing without an Apple development account.

For automatic refresh run `python3 macos/schedule.py` once. To stop it, run
`launchctl bootout gui/$(id -u) ~/Library/LaunchAgents/sh.tokonomi.widget.refresh.plist`
and remove that plist.

## Check a missing widget

Older command-line builds started the extension at Swift main and crashed during discovery. Rebuild with the current script, which uses the same `_NSExtensionMain` entry point as Xcode. Refreshing the snapshot alone cannot fix a startup crash.

Check the signature and confirm that only the installed copy is registered.

    app="$HOME/Applications/Tokonomi.app"
    codesign --verify --deep --strict "$app"
    pluginkit -m -A -D -v -i sh.tokonomi.desktop.Usage

On macOS 27.2.1 both the command-line and Xcode builds loaded small and medium timelines in WidgetKit Simulator. To repeat the test, open WidgetKit Simulator, choose Tokonomi and check both sizes under Timeline. Check the path under Info if you see duplicate entries. Verify placement separately in Edit Widgets.

## Develop in Xcode

With full Xcode and XcodeGen installed, run `cd macos && xcodegen generate && open Tokonomi.xcodeproj`. Build the Tokonomi scheme for My Mac. The app embeds Usage.appex. See Apple's [widget debugging guide](https://developer.apple.com/documentation/widgetkit/debugging-widgets).

For a provisioned build, set `TOKONOMI_ID` to an available bundle ID and choose the same development team for both targets. The extension adds `.Usage` automatically. Regenerating the project discards local signing choices.
