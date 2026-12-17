#!/bin/bash
set -eu
dest="$HOME/Applications/Tokonomi.app"
version=1.0
build=13
case "${1:-}" in
  --install)
    command -v tokonomi >/dev/null || { echo "Install the Tokonomi CLI first. See macos/README.md." >&2; exit 1; }
    command -v python3 >/dev/null || { echo "Install Python 3 first." >&2; exit 1; }
    ;;
  --package)
    [[ $# == 4 && "$3" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$4" =~ ^[1-9][0-9]*$ ]] || exit 2
    dest="$(cd "$2" && pwd)/Tokonomi.app"
    version=$3
    build=$4
    ;;
  "") ;;
  *) echo "Usage: bash macos/build.sh [--install | --package DIR VERSION BUILD]" >&2; exit 1 ;;
esac
cd "$(dirname "$0")"
if [[ -e "$dest" || -L "$dest" ]]; then
  if [[ "${1:-}" != --install || -L "$dest" || ! -f "$dest/Contents/Resources/refresh.py" ||
        "$(plutil -extract CFBundleIdentifier raw "$dest/Contents/Info.plist")" != sh.tokonomi.desktop ]]; then
    echo "Move the existing $dest aside first." >&2
    exit 1
  fi
  if ps -x -o comm= | grep -Fxq "$dest/Contents/MacOS/Tokonomi"; then
    echo "Quit Tokonomi with Command-Q, then run this command again." >&2
    exit 1
  fi
fi

# Build and verify before touching a previous installation.
mkdir -p "$(dirname "$dest")"
stage=$(mktemp -d "$(dirname "$dest")/.tokonomi.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/Tokonomi.app"
ext="$app/Contents/PlugIns/Usage.appex"
mkdir -p "$ext/Contents/MacOS" "$app/Contents/"{MacOS,Resources}
target="$(uname -m)-apple-macos14"
# Match Xcode's extension entry point so macOS bootstraps WidgetKit before Swift main.
swiftc -target "$target" -O -parse-as-library -D WIDGET -application-extension \
  -Xlinker -e -Xlinker _NSExtensionMain -module-name TokonomiUsage \
  Shared.swift Widget.swift -o "$ext/Contents/MacOS/Usage"
swiftc -target "$target" Shared.swift Widget.swift Host.swift -o "$app/Contents/MacOS/Tokonomi"
bash icon.sh "$app/Contents/Resources/Tokonomi.icns"
cp refresh.py schedule.py ../website/public/tools/*.png "$app/Contents/Resources/"
mkdir -p "$ext/Contents/Resources"
cp ../website/public/tools/*.png "$ext/Contents/Resources/"
for bundle in "$ext" "$app"; do
  entitlements=Host.entitlements
  name=Tokonomi
  id=sh.tokonomi.desktop
  type=APPL
  extra='<key>CFBundleIconFile</key><string>Tokonomi.icns</string>'
  if [[ "$bundle" == "$ext" ]]; then
    entitlements=Usage.entitlements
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
<key>CFBundleVersion</key><string>$build</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
$extra
</dict></plist>
PLIST
  printf "%s????" "$type" > "$bundle/Contents/PkgInfo"
  if [[ "${IDENTITY:-}" == "Developer ID Application: "* ]]; then
    codesign -f --options runtime --timestamp -s "$IDENTITY" --entitlements "$entitlements" "$bundle"
  else
    codesign -f -s "${IDENTITY:--}" --entitlements "$entitlements" "$bundle"
  fi
done
codesign --verify --deep --strict "$app"
if [[ -d "$dest" ]]; then
  backup="$HOME/.local/share/tokonomi-widget"
  mkdir -p -m 700 "$backup"
  ditto -c -k --keepParent "$dest" "$stage/previous.zip"
  mv "$stage/previous.zip" "$backup/previous.zip"
  mv "$dest" "$stage/previous.bundle"
fi
if ! mv "$app" "$dest"; then
  if [[ -d "$stage/previous.bundle" ]]; then mv "$stage/previous.bundle" "$dest"; fi
  exit 1
fi
if [[ "${1:-}" == --package ]]; then exit 0; fi
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$dest"
pluginkit -a "$dest/Contents/PlugIns/Usage.appex"
if [[ "${1:-}" == --install ]]; then
  python3 schedule.py
  open "$dest"
  echo "Right-click the desktop, choose Edit Widgets and search for Tokonomi."
else
  echo "Built $dest. Refresh the snapshot and open the app before searching Edit Widgets."
fi
