#!/bin/bash
set -eu
cd "$(dirname "$0")"
app="$HOME/Applications/Tokonomi.app"
ext="$app/Contents/PlugIns/Usage.appex"
test ! -e "$app" || { echo "Move the existing Tokonomi.app aside first"; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$ext/Contents/MacOS" "$app/Contents/"{MacOS,Resources}
target="$(uname -m)-apple-macos14"
swiftc -target "$target" -D WIDGET -application-extension Shared.swift Widget.swift -o "$ext/Contents/MacOS/Usage"
swiftc -target "$target" Shared.swift Widget.swift Host.swift -o "$app/Contents/MacOS/Tokonomi"
cp refresh.py ../website/public/tools/*.png "$app/Contents/Resources/"
for bundle in "$ext" "$app"; do
  name=Tokonomi
  id=sh.tokonomi.desktop
  type=APPL
  extra=""
  permissions='<key>com.apple.security.temporary-exception.files.home-relative-path.read-only</key><array><string>/.local/share/tokonomi-widget/usage.json</string></array>'
  if [[ "$bundle" == "$ext" ]]; then
    name=Usage
    id=$id.Usage
    type=XPC!
    extra='<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.widgetkit-extension</string></dict>'
  fi
  cat > "$bundle/Contents/Info.plist" <<PLIST
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$id</string>
<key>CFBundleExecutable</key><string>$name</string>
<key>CFBundleName</key><string>Tokonomi</string>
<key>CFBundlePackageType</key><string>$type</string>
<key>CFBundleVersion</key><string>4</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
$extra
</dict></plist>
PLIST
  cat > "$tmp/entitlements.plist" <<PLIST
<plist version="1.0"><dict>
<key>com.apple.security.app-sandbox</key><true/>
$permissions
</dict></plist>
PLIST
  codesign -f -s "${IDENTITY:--}" --entitlements "$tmp/entitlements.plist" "$bundle"
done
codesign --verify --deep --strict "$app"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app"
pluginkit -a "$ext"
