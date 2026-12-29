#!/bin/bash
# Stage the companion separately from the CLI release process.
set -euo pipefail
if [[ $# != 4 || ( "$1" != --smoke && "$1" != --release ) ||
      ! "$2" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! "$3" =~ ^[1-9][0-9]*$ ]]; then
  echo "Usage: bash macos/package.sh --smoke|--release VERSION BUILD NEW_OUTPUT_DIR" >&2
  exit 2
fi
mode=$1
version=$2
build=$3
if [[ "$mode" == --smoke ]]; then
  export IDENTITY=-
elif [[ "${IDENTITY:-}" != "Developer ID Application: "* || -z "${NOTARY_PROFILE:-}" ]]; then
  echo "Set IDENTITY to a Developer ID Application identity and NOTARY_PROFILE to a Keychain profile." >&2
  exit 1
fi

mkdir "$4"
out=$(cd "$4" && pwd)
cd "$(dirname "$0")"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/Tokonomi.app"
arch=$(uname -m)
case "$arch" in
  arm64) brew_arch=arm64 ;;
  x86_64) brew_arch=intel ;;
  *) exit 1 ;;
esac
bash build.sh --package "$stage" "$version" "$build"
if [[ "$mode" == --release ]]; then
  ditto -c -k --keepParent "$app" "$stage/submit.zip"
  xcrun notarytool submit "$stage/submit.zip" --keychain-profile "$NOTARY_PROFILE" --wait \
    --output-format plist > "$stage/result.plist"
  if [[ "$(plutil -extract status raw "$stage/result.plist")" != Accepted ]]; then
    plutil -p "$stage/result.plist" >&2
    exit 1
  fi
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  spctl --assess --type execute "$app"
fi
codesign --verify --deep --strict "$app"
archive="Tokonomi-widget-$version-$arch.zip"
if [[ "$mode" == --smoke ]]; then archive="LOCAL-ONLY-$archive"; fi
ditto -c -k --keepParent "$app" "$out/$archive"
unzip -tq "$out/$archive"
sha=$(shasum -a 256 < "$out/$archive" | cut -d' ' -f1)
sed -e "s/@VERSION@/$version/g" -e "s/@SHA@/$sha/g" -e "s/@ARCH@/$brew_arch/g" \
    -e "s/@ZIP@/$archive/g" tokonomi-widget.rb.in > "$out/tokonomi-widget.rb"
echo "$sha  $archive"
