#!/bin/bash
# Installs (or updates) the latest app release on this Mac:
#   curl -fsSL https://raw.githubusercontent.com/OLLAMA123/barwatch/main/scripts/install.sh | bash
# Downloads the release zip, checks it against the release's SHA256SUMS.txt, replaces
# /Applications/Top Frame.app, clears the download quarantine (the build is ad-hoc signed, not
# notarized) and opens it. BARWATCH_DEST=<folder> installs elsewhere; BARWATCH_NO_OPEN=1 skips
# opening it.
set -euo pipefail
repo=OLLAMA123/barwatch
bundle_id=io.github.ollama123.barwatch
# Update the copy that is already installed (also in ~/Applications), so the login item and
# permissions keep pointing at it.
dest=${BARWATCH_DEST:-/Applications}
if [ -z "${BARWATCH_DEST:-}" ] && [ ! -d "/Applications/Top Frame.app" ] && [ ! -d /Applications/Barwatch.app ] &&
  { [ -d "$HOME/Applications/Top Frame.app" ] || [ -d "$HOME/Applications/Barwatch.app" ]; }; then
  dest="$HOME/Applications"
fi
api=$(curl -fsSL -H "Accept: application/vnd.github+json" "https://api.github.com/repos/$repo/releases/latest")
asset() { printf '%s\n' "$api" | grep -o "\"browser_download_url\": *\"[^\"]*$1\"" | head -n 1 | sed 's/.*"\(https[^"]*\)"$/\1/'; }
zip_url=$(asset 'macOS.zip'); sums_url=$(asset 'SHA256SUMS.txt')
[ -n "$zip_url" ] || { echo "barwatch: no release zip found" >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"; [ -z "${staged:-}" ] || rm -rf "$staged"' EXIT
name=${zip_url##*/}
echo "Downloading $name"
curl -fL --progress-bar "$zip_url" -o "$tmp/$name"
if [ -n "$sums_url" ]; then
  curl -fsSL "$sums_url" -o "$tmp/SHA256SUMS.txt"
  (cd "$tmp" && grep " $name\$" SHA256SUMS.txt | shasum -a 256 -c -) || { echo "barwatch: checksum mismatch, nothing installed" >&2; exit 1; }
fi
ditto -x -k "$tmp/$name" "$tmp/app"
source_app="$tmp/app/Barwatch.app"
plist_value() { /usr/bin/plutil -extract "$2" raw -o - "$1/Contents/Info.plist" 2>/dev/null; }
is_our_app() { [ "$(plist_value "$1" CFBundleIdentifier)" = "$bundle_id" ]; }
is_our_app "$source_app" || { echo "barwatch: unexpected app bundle" >&2; exit 1; }
app_name=$(plist_value "$source_app" CFBundleName)
case "$app_name" in
  "Top Frame"|Barwatch) ;;
  *) echo "barwatch: unexpected app name" >&2; exit 1 ;;
esac
target="$dest/$app_name.app"
legacy="$dest/Barwatch.app"
if { [ -e "$target" ] || [ -L "$target" ]; } && ! is_our_app "$target"; then
  echo "barwatch: refusing to replace an unrelated app at $target" >&2
  exit 1
fi

mkdir -p "$dest"
staged=$(mktemp -d "$dest/.barwatch-install.XXXXXXXX")
ditto "$source_app" "$staged/new.app"
xattr -dr com.apple.quarantine "$staged/new.app" 2>/dev/null || true
# A running copy (wherever it lives) would keep the old version alive and block the new one.
osascript -e "quit app id \"$bundle_id\"" >/dev/null 2>&1 || true
pkill -x barwatch >/dev/null 2>&1 || true
if [ -e "$target" ] || [ -L "$target" ]; then
  mv "$target" "$staged/previous.app"
fi
if ! mv "$staged/new.app" "$target"; then
  if { [ -e "$staged/previous.app" ] || [ -L "$staged/previous.app" ]; } && ! mv "$staged/previous.app" "$target"; then
    echo "barwatch: previous app preserved at $staged/previous.app" >&2
    staged=
  fi
  exit 1
fi
if [ "$target" != "$legacy" ] && is_our_app "$legacy"; then
  login_agent="${HOME:-}/Library/LaunchAgents/Barwatch.plist"
  if [ "$dest" = /Applications ] && [ -f "$login_agent" ] && [ ! -L "$login_agent" ] &&
    [ "$(/usr/bin/plutil -extract ProgramArguments.0 raw -o - "$login_agent" 2>/dev/null)" = "$legacy/Contents/MacOS/barwatch" ] &&
    ! /usr/bin/plutil -replace ProgramArguments.0 -string "$target/Contents/MacOS/barwatch" "$login_agent"; then
    echo "barwatch: kept the old app because its launch-at-login path could not be updated" >&2
  else
    rm -rf "$legacy"
  fi
fi
installed_version=$("$target/Contents/MacOS/barwatch" --version)
echo "Installed $app_name ${installed_version#barwatch } in $dest"
[ "${BARWATCH_NO_OPEN:-0}" = 1 ] || open "$target"
