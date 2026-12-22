#!/usr/bin/env bash
#
# Opens the finished Subly.dmg the way a user would, and checks that the app
# in it starts, stays up and draws its window.
#
#   scripts/smoke-test-macos.sh [dist/Subly.dmg] [folder for screenshots]
#
# The app plays its built-in demo, so no model, key or video is needed.
set -euo pipefail

dmg=${1:-dist/Subly.dmg}
shots=${2:-dist/screenshots}
work=$(mktemp -d)
mkdir -p "$shots"
pid=

cleanup() {
  [[ -z $pid ]] || kill "$pid" 2>/dev/null || true
  hdiutil detach "$work/dmg" -quiet 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$work/dmg" -quiet
[[ -L $work/dmg/Applications ]] || { echo "the disk image has no Applications shortcut" >&2; exit 1; }
cp -R "$work/dmg/Subly.app" "$work/"
codesign --verify --deep --strict "$work/Subly.app"
"$work/Subly.app/Contents/MacOS/ffmpeg" -hide_banner -version | head -1

SUBLY_DEMO=1 SUBLY_HOME="$work/home" "$work/Subly.app/Contents/MacOS/Subly" >"$work/log.txt" 2>&1 &
pid=$!
SECONDS=0
for second in 4 12; do
  while ((SECONDS < second)); do
    if ! kill -0 "$pid" 2>/dev/null; then
      status=0
      wait "$pid" || status=$?
      pid=
      echo "Subly quit after $SECONDS s with status $status:" >&2
      cat "$work/log.txt" >&2
      exit 1
    fi
    sleep 0.5
  done
  screencapture -x "$shots/after-${second}s.png" || echo "(no screenshot: screencapture isn't allowed here)"
done
cat "$work/log.txt"

# A window that stays blank is as bad as a crash, so read what is on screen.
last=$shots/after-12s.png
if [[ -f $last ]] && words=$(swift "$(dirname "$0")/read-screenshot.swift" "$last"); then
  echo "On screen (% across, % down, words):"
  echo "$words"
  if [[ $words != *"Add videos"* ]]; then
    echo "Subly is running, but its window isn't on the screen" >&2
    exit 1
  fi
else
  echo "(couldn't read the screen, so nobody has checked what the window shows)"
fi
echo "Subly started and was still running after $SECONDS s"
