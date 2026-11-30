#!/bin/bash
# Installs (or updates) the latest Barwatch release on this Mac:
#   curl -fsSL https://raw.githubusercontent.com/OLLAMA123/barwatch/main/scripts/install.sh | bash
# Downloads the release zip, checks it against the release's SHA256SUMS.txt, replaces
# /Applications/Barwatch.app, clears the download quarantine (the build is ad-hoc signed, not
# notarized) and opens it. BARWATCH_DEST=<folder> installs elsewhere; BARWATCH_NO_OPEN=1 skips
# opening it.
set -euo pipefail
repo=OLLAMA123/barwatch
dest=${BARWATCH_DEST:-/Applications}
api=$(curl -fsSL -H "Accept: application/vnd.github+json" "https://api.github.com/repos/$repo/releases/latest")
asset() { printf '%s\n' "$api" | grep -o "\"browser_download_url\": *\"[^\"]*$1\"" | head -n 1 | sed 's/.*"\(https[^"]*\)"$/\1/'; }
zip_url=$(asset 'macOS.zip'); sums_url=$(asset 'SHA256SUMS.txt')
[ -n "$zip_url" ] || { echo "barwatch: no release zip found" >&2; exit 1; }
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
name=${zip_url##*/}
echo "Downloading $name"
curl -fL --progress-bar "$zip_url" -o "$tmp/$name"
if [ -n "$sums_url" ]; then
  curl -fsSL "$sums_url" -o "$tmp/SHA256SUMS.txt"
  (cd "$tmp" && grep " $name\$" SHA256SUMS.txt | shasum -a 256 -c -) || { echo "barwatch: checksum mismatch, nothing installed" >&2; exit 1; }
fi
ditto -x -k "$tmp/$name" "$tmp/app"
[ -d "$tmp/app/Barwatch.app" ] || { echo "barwatch: unexpected archive layout" >&2; exit 1; }
if [ "$dest" = /Applications ]; then
  osascript -e 'quit app "Barwatch"' >/dev/null 2>&1 || true
  pkill -x barwatch >/dev/null 2>&1 || true
fi
mkdir -p "$dest"
rm -rf "$dest/Barwatch.app"
ditto "$tmp/app/Barwatch.app" "$dest/Barwatch.app"
xattr -dr com.apple.quarantine "$dest/Barwatch.app" 2>/dev/null || true
echo "Installed $("$dest/Barwatch.app/Contents/MacOS/barwatch" --version) in $dest"
[ "${BARWATCH_NO_OPEN:-0}" = 1 ] || open "$dest/Barwatch.app"
