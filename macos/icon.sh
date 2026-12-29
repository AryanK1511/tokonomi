#!/bin/bash
# Compile the dashboard's gate mark into a macOS app icon using built-in tools.
set -eu
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
icons="$tmp/Tokonomi.iconset"
mkdir "$icons"
cat > "$tmp/icon.svg" <<SVG
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="1024" height="1024">
  <linearGradient id="tile" x2="0" y2="1">
    <stop stop-color="#39393e"/><stop offset="1" stop-color="#111113"/>
  </linearGradient>
  <rect x="9" y="10" width="82" height="82" rx="19" fill="#000" opacity=".14"/>
  <rect x="9" y="9" width="82" height="82" rx="19" fill="url(#tile)"/>
  <rect x="9.5" y="9.5" width="81" height="81" rx="18.5" fill="none" stroke="#fff" stroke-opacity=".12"/>
  $(sed 's/<svg /<svg x="20" y="20" width="60" height="60" /' "$(dirname "$0")/../web/public/favicon.svg")
</svg>
SVG

for size in 16 32 128 256 512; do
  base="$icons/icon_${size}x${size}"
  sips -s format png -z "$size" "$size" "$tmp/icon.svg" --out "$base.png" >/dev/null
  sips -s format png -z "$((size*2))" "$((size*2))" "$tmp/icon.svg" --out "$base@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$1"
