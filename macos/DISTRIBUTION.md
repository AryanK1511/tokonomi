# Releasing the macOS companion

This is a proposed distribution path for the widget. The CLI has a separate release process. No widget cask is published by these scripts. Use the [source installer](README.md) today.

## Test the package locally

From a clean checkout on the target Mac, follow the [build prerequisites](README.md) and choose a new output directory. The build targets the current architecture. The example uses version 1.0.0 and build 14.

```sh
bash macos/package.sh --smoke 1.0.0 14 /tmp/widget-smoke
ruby -c /tmp/widget-smoke/tokonomi-widget.rb
```

This builds an ad hoc signed app and verifies the nested signature and ZIP. It also generates a matching cask for inspection. It does not register the app, change your refresh job or contact the notary service. Never publish the LOCAL-ONLY archive or its cask.

## Maintainer release checklist

1. Use a release Mac with full Xcode and a **Developer ID Application** identity owned by the upstream team. Configure an [Apple notarytool Keychain profile](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution). Keep credentials outside the checkout.
2. Choose a new version and increasing build number. Set `IDENTITY` to the full name shown by `security find-identity -v -p codesigning` and `NOTARY_PROFILE` to the saved profile name. Export both in the release shell. The following command submits the signed app to Apple.

   ```sh
   bash macos/package.sh --release 1.0.0 14 /tmp/widget-release
   ```

3. Require a successful exit. The script signs the extension first, enables the hardened runtime, requests a timestamp, waits for acceptance, staples the ticket and checks Gatekeeper. It hashes the final ZIP after stapling.
4. On a separate Mac, download and extract the ZIP. Verify the signature and Gatekeeper assessment, launch the app and check that both sizes appear in Edit Widgets. Verify the sandbox can read the snapshot and save settings. Test the cask install, upgrade and removal in a staging tap before announcing support.
5. Upload the final ZIP to the upstream repository under the matching `widget-v1.0.0` tag. Confirm the downloaded SHA-256 matches the generated cask. Submit `tokonomi-widget.rb` as `Casks/tokonomi-widget.rb` in the upstream Homebrew tap. The generated cask targets one architecture. Supporting both requires building and notarizing both archives and combining the two URLs and checksums in a single cask.

## Once the cask is published

Use Homebrew 7 or later. When migrating from source, follow the [removal steps](README.md#remove-the-widget) and keep the snapshot and preferences. A second installed copy can confuse Edit Widgets.

```sh
brew install --cask aryank1511/tap/tokonomi-widget
tokonomi-widget-setup
open -a Tokonomi
```

The cask depends on Python and the stable CLI. Run setup as the signed-in user. It reads existing usage and installs the per-user refresh job. Re-run setup after a cask upgrade. Remove with `brew uninstall --cask tokonomi-widget`. The usage database and preferences stay in place.

```sh
brew upgrade --cask tokonomi-widget && tokonomi-widget-setup
```

### Optional scheduled upgrades

The app and CLI perform no background installs. If you already manage software updates with a scheduler, run the upgrade command above as your login user with Homebrew on PATH. To opt in with launchd instead, run the following **after** the first successful cask installation. This creates a separate daily Homebrew job. Upgrading may quit the app window.

```sh
prefix="$(brew --prefix)"
job="$HOME/Library/LaunchAgents/sh.tokonomi.widget.brew-upgrade.plist"
cat > "$job" <<PLIST
<plist version="1.0"><dict>
<key>Label</key><string>sh.tokonomi.widget.brew-upgrade</string>
<key>ProgramArguments</key><array>
<string>/bin/sh</string><string>-c</string>
<string>"$prefix/bin/brew" upgrade --cask tokonomi-widget &amp;&amp; "$prefix/bin/tokonomi-widget-setup"</string>
</array>
<key>StartInterval</key><integer>86400</integer>
</dict></plist>
PLIST
plutil -lint "$job" && launchctl bootstrap "gui/$(id -u)" "$job"
```

To opt out or before uninstalling the cask, remove only the upgrade job.

```sh
job="$HOME/Library/LaunchAgents/sh.tokonomi.widget.brew-upgrade.plist"
launchctl bootout "gui/$(id -u)" "$job"
rm -f "$job"
```
