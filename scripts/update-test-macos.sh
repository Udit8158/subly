#!/usr/bin/env bash
#
# Lets an "old" Subly update itself to the one in dist/Subly.dmg, by pressing
# its buttons. The release comes from this machine instead of from GitHub.
# Along the way it presses ⌘+ once, to see that the app zooms by one step.
#
#   scripts/update-test-macos.sh [dist/Subly.dmg] [folder for screenshots]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
dmg=$(cd "$(dirname "${1:-dist/Subly.dmg}")" && pwd)/Subly.dmg
shots=${2:-dist/screenshots}
mkdir -p "$shots"
# The real path, because that is how running programs are listed.
work=$(cd "$(mktemp -d)" && pwd -P)
app=$work/Applications/Subly.app
old=''
server=''

die() {
  echo "update-test: $*" >&2
  cat "$work/log.txt" >&2 || true
  screencapture -x "$shots/update-failed.png" && swift "$here/screen.swift" read "$shots/update-failed.png" >&2
  exit 1
}
cleanup() {
  pkill -f "$app/Contents/MacOS/Subly" || true
  [[ -z $server ]] || kill "$server" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

mkdir -p "$work/Applications" "$work/release" "$work/dmg"
hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$work/dmg" -quiet
cp -R "$work/dmg/Subly.app" "$app"
hdiutil detach "$work/dmg" -quiet
version=$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")

cp "$dmg" "$work/release/"
cat >"$work/release/latest.json" <<JSON
{"tag_name": "v$version", "assets": [{
  "name": "Subly.dmg", "size": $(stat -f %z "$dmg"),
  "digest": "sha256:$(shasum -a 256 "$dmg" | cut -d' ' -f1)",
  "browser_download_url": "http://127.0.0.1:8765/Subly.dmg"}]}
JSON
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$work/release" >/dev/null 2>&1 &
server=$!
sleep 1

SUBLY_DEMO=1 SUBLY_HOME="$work/home" SUBLY_PRETEND_VERSION=0.1.0 \
  SUBLY_UPDATE_URL=http://127.0.0.1:8765/latest.json \
  "$app/Contents/MacOS/Subly" >"$work/log.txt" 2>&1 &
old=$!
before=$(stat -f %i "$app")
sleep 8
osascript -e "tell application \"System Events\" to set frontmost of (first process whose unix id is $old) to true" || true
sleep 1

osascript -e 'tell application "System Events" to keystroke "=" using command down' || die "couldn't press a key"
sleep 2
zoom=$(plutil -extract zoom raw -o - "$work/home/settings.json" 2>/dev/null || echo "not saved")
[[ $zoom == 110 ]] || die "one press of ⌘+ made the zoom $zoom instead of 110"
echo "ok  ⌘+ zooms by one step"

screencapture -x "$shots/update-offered.png"
swift "$here/screen.swift" read "$shots/update-offered.png"
swift "$here/screen.swift" click "$shots/update-offered.png" Update || die "there is no Update button"

for ((i = 0; i < 60; i++)); do
  new=$(pgrep -f "^$app/Contents/MacOS/Subly" || true)
  [[ -n $new && $new != "$old" ]] && break
  sleep 0.5
done
[[ -n $new && $new != "$old" ]] || die "Subly didn't reopen"
[[ $(stat -f %i "$app") != "$before" ]] || die "Subly reopened, but it is still the old one"
codesign --verify --deep --strict "$app" || die "the new app's signature is broken"
[[ $(find "$work/Applications" -mindepth 1 -maxdepth 1 | wc -l) -eq 1 ]] || die "the update left files behind"
sleep 5
kill -0 "$new" || die "the new Subly quit again"
screencapture -x "$shots/updated.png"
echo "ok  Subly replaced itself with $version and reopened (process $old, now $new)"
