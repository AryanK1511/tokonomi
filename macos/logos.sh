#!/bin/bash
# The integration registry owns the artwork. Name each resource by its tool ID.
set -eu
source_dir="$1"
dest="$2"
mkdir -p "$dest"
for logo in "$source_dir"/*/logo.png; do
  tool=$(basename "$(dirname "$logo")")
  cp "$logo" "$dest/$tool.png"
done
