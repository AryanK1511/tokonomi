#!/bin/bash
set -eu
dest="$HOME/Applications/Tokonomi.app"
version=1.0
build=18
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
# Xcode extracts the App Intents metadata needed by the system widget editor.
# Generate outside the checkout to preserve any local signing changes.
if [[ -z "${DEVELOPER_DIR:-}" && -d /Applications/Xcode.app ]]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi
command -v xcodegen >/dev/null || { echo "Install XcodeGen with brew install xcodegen." >&2; exit 1; }
xcrun --find appintentsmetadataprocessor >/dev/null || { echo "Select full Xcode. See macos/README.md." >&2; exit 1; }
target_dir="${CARGO_TARGET_DIR:-$PWD/../target}"
cargo build --locked --release -p tokonomi-integrations --example widget_catalog --target-dir "$target_dir"
mkdir "$stage/macos"
cp *.swift *.entitlements *-Info.plist project.yml icon.sh logos.sh refresh.py "$stage/macos/"
ln -s "$PWD/../crates" "$stage/crates"
ln -s "$PWD/../web" "$stage/web"
(
  cd "$stage/macos"
  xcodegen generate
  xcodebuild -quiet -project Tokonomi.xcodeproj -scheme Tokonomi -configuration Release \
    -derivedDataPath "$stage/Derived" -destination "platform=macOS,arch=$(uname -m)" \
    ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO CURRENT_PROJECT_VERSION="$build" MARKETING_VERSION="$version" build
)
# Xcode registers its unsigned build product. Leaving that temporary path
# registered can make chronod ignore the installed extension.
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
product="$stage/Derived/Build/Products/Release/Tokonomi.app"
"$lsregister" -u "$product"
ditto "$product" "$app"
cp schedule.py "$app/Contents/Resources/"
catalog="$app/Contents/MacOS/widget_catalog"
cp "$target_dir/release/examples/widget_catalog" "$catalog"
if [[ "${IDENTITY:-}" == "Developer ID Application: "* ]]; then
  codesign -f --options runtime --timestamp -s "$IDENTITY" "$catalog"
else
  codesign -f -s "${IDENTITY:--}" "$catalog"
fi
if [[ ! -s "$ext/Contents/Resources/Metadata.appintents/extract.actionsdata" ]]; then
  echo "Missing Edit Widget metadata." >&2
  exit 1
fi
for bundle in "$ext" "$app"; do
  entitlements=Host.entitlements
  if [[ "$bundle" == "$ext" ]]; then entitlements=Usage.entitlements; fi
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
"$lsregister" -f "$dest"
pluginkit -a "$dest/Contents/PlugIns/Usage.appex"
if [[ "${1:-}" == --install ]]; then
  python3 schedule.py
  open "$dest"
  echo "Right-click the desktop, choose Edit Widgets and search for Tokonomi."
else
  echo "Built $dest. Refresh the snapshot and open the app before searching Edit Widgets."
fi
