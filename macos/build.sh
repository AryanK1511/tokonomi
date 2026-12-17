#!/bin/bash
set -eu
cd "$(dirname "$0")"
app="$HOME/Applications/Tokonomi.app"
ext="$app/Contents/PlugIns/Usage.appex"
test ! -e "$app" || { echo "Move the existing Tokonomi.app aside first"; exit 1; }
mkdir -p "$ext/Contents/MacOS" "$app/Contents/"{MacOS,Resources}
target="$(uname -m)-apple-macos14"
# Match Xcode's extension entry point so macOS bootstraps WidgetKit before Swift main.
swiftc -target "$target" -O -parse-as-library -D WIDGET -application-extension \
  -Xlinker -e -Xlinker _NSExtensionMain -module-name TokonomiUsage \
  Shared.swift Widget.swift -o "$ext/Contents/MacOS/Usage"
swiftc -target "$target" Shared.swift Widget.swift Host.swift -o "$app/Contents/MacOS/Tokonomi"
cp refresh.py ../website/public/tools/*.png "$app/Contents/Resources/"
mkdir -p "$ext/Contents/Resources"
cp ../website/public/tools/{claude_code,codex,antigravity}.png "$ext/Contents/Resources/"
for bundle in "$ext" "$app"; do
  name=Tokonomi
  id=sh.tokonomi.desktop
  type=APPL
  extra=""
  if [[ "$bundle" == "$ext" ]]; then
    name=Usage
    id=$id.Usage
    type=XPC!
    extra='<key>NSExtension</key><dict><key>NSExtensionPointIdentifier</key><string>com.apple.widgetkit-extension</string></dict>'
  fi
  cat > "$bundle/Contents/Info.plist" <<PLIST
<plist version="1.0"><dict>
<key>CFBundleDisplayName</key><string>Tokonomi</string>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
<key>CFBundleIdentifier</key><string>$id</string>
<key>CFBundleExecutable</key><string>$name</string>
<key>CFBundleName</key><string>$name</string>
<key>CFBundlePackageType</key><string>$type</string>
<key>CFBundleVersion</key><string>8</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
$extra
</dict></plist>
PLIST
  printf "%s????" "$type" > "$bundle/Contents/PkgInfo"
  codesign -f -s "${IDENTITY:--}" --entitlements Usage.entitlements "$bundle"
done
codesign --verify --deep --strict "$app"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app"
pluginkit -a "$ext"
echo "Built $app. Refresh the snapshot and open the app before searching Edit Widgets."
