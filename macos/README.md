# Tokonomi for macOS

**The command-line build opens a standalone window.** On macOS 27.2.1 the ad hoc extension registered with PlugInKit but crashed in ExtensionFoundation during gallery discovery. Searching for Tokonomi in Edit Widgets returned no results. The signed Xcode instructions below are an unverified development path.

## Local window

Use a macOS 26 or newer SDK and Swift command line tools to build for macOS 14 or newer. Install Python 3 and put Tokonomi on PATH. Run from the repository root.

    bash macos/build.sh
    app="$HOME/Applications/Tokonomi.app"
    python3 "$app/Contents/Resources/refresh.py" "$(command -v tokonomi)"
    open "$app"

Open Tokonomi to see usage and press Command-O for the dashboard. Small and medium layouts show up to three tools. With more tools, they show the leading two and combine the rest as Other. The medium layout also shows each share in a ring. The total includes all tools and excludes unpriced usage. The date range starts 29 calendar days before today and includes today. CLI reporting boundaries can differ from a rolling Hub window.

Run the refresh command again to update the snapshot, or schedule it with launchd. The helper runs the local CLI without scanning and shares only aggregate values, names, logos, a timestamp and a partial flag. No dashboard credentials are needed. The CLI can refresh its normal price cache.

The default ad hoc signature is for local development. Both sandboxed targets request read-only access to the single snapshot at ~/.local/share/tokonomi-widget/usage.json via a temporary file entitlement. Move the app aside before rebuilding. PlugInKit registration alone does not confirm that WidgetKit can load the extension.

For automatic refresh run `python3 macos/schedule.py` once. To stop it, run
`launchctl bootout gui/$(id -u) ~/Library/LaunchAgents/sh.tokonomi.widget.refresh.plist`
and remove that plist.


## Widget Gallery development

Use full Xcode with an Apple development team and XcodeGen to build with provisioning. This path still needs validation with a signed build.

1. Run `cd macos && xcodegen generate && open Tokonomi.xcodeproj`.
2. In project build settings, set `TOKONOMI_ID` to a bundle ID available to your team. The extension adds `.Usage` automatically. In Signing & Capabilities choose the same team for both targets and enable automatic signing.
3. Build the Tokonomi scheme for My Mac. Check that Xcode embeds and signs Usage.appex. Quit the local build and move it aside before copying the signed app into ~/Applications. Run the refresh command above and launch the signed app.
4. Right-click the desktop, choose Edit Widgets and search for Tokonomi. Verify both sizes with the same snapshot. If absent, run the Usage target in Xcode to inspect WidgetKit startup. Apple documents [debugging widgets](https://developer.apple.com/documentation/widgetkit/debugging-widgets).

The generated project is disposable. Regenerating it discards local signing choices.


### Check a missing widget

Run these checks after launching the signed app.

    app="$HOME/Applications/Tokonomi.app"
    ext="$app/Contents/PlugIns/Usage.appex"
    codesign --verify --deep --strict "$app"
    for bundle in "$app" "$ext"; do
        codesign -dv --verbose=2 "$bundle" 2>&1 | grep -E 'Identifier=|Signature=|Authority='
    done
    pluginkit -m -A -D -v -p com.apple.widgetkit-extension | grep -i tokonomi

Confirm that both targets have the same team identifier and the registered path points to the intended copy. If the extension is registered but absent from Edit Widgets, check Console for a recent Usage crash and a failed descriptor query from chronod. Refreshing the usage snapshot only changes the data shown after the extension loads.
