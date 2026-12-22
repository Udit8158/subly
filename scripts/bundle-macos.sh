#!/usr/bin/env bash
#
# Builds Subly.app and Subly.dmg into dist/. Run it on an Apple Silicon Mac
# with Rust, CMake and the Xcode command line tools installed.
#
#   scripts/bundle-macos.sh
#
# Without an Apple Developer ID the app gets an "ad-hoc" signature: it runs,
# but macOS asks the user to confirm the first launch. To avoid that, set
#
#   SIGN_IDENTITY     "Developer ID Application: Name (TEAMID)"
#   NOTARY_APPLE_ID, NOTARY_TEAM_ID, NOTARY_PASSWORD
#
# where NOTARY_PASSWORD is an app-specific password.
#
# SUBLY_OPENAI_API_KEY, if set, is built into the app. Anyone who has the app
# can read that key out of it.
set -euo pipefail

die() { echo "bundle-macos: $*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || die "this has to run on an Apple Silicon Mac"

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

target=aarch64-apple-darwin
target_dir=${CARGO_TARGET_DIR:-$root/target}
ffmpeg_dir=${FFMPEG_DIR:-$root/target/ffmpeg}
identity=${SIGN_IDENTITY:--}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "no plain x.y.z version in Cargo.toml"

export MACOSX_DEPLOYMENT_TARGET=13.0
export CMAKE_OSX_DEPLOYMENT_TARGET=$MACOSX_DEPLOYMENT_TARGET
# whisper.cpp otherwise tunes itself to the chip it is compiled on, and an app
# built on a new Mac would crash on an M1.
export GGML_NATIVE=OFF

step "Building Subly $version"
cargo build --release --locked --target "$target" -p subly

if [[ ! -x $ffmpeg_dir/ffmpeg ]]; then
  step "Building ffmpeg"
  scripts/build-ffmpeg.sh "$ffmpeg_dir"
fi

step "Assembling Subly.app"
app=dist/Subly.app
rm -rf dist
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/Licences"
sed "s/__VERSION__/$version/" packaging/Info.plist >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
install -m 755 "$target_dir/$target/release/subly" "$app/Contents/MacOS/Subly"
install -m 755 "$ffmpeg_dir/ffmpeg" "$app/Contents/MacOS/ffmpeg"
cp packaging/Subly.icns "$app/Contents/Resources/"
cp packaging/licenses/*.txt "$app/Contents/Resources/Licences/"
cp "$ffmpeg_dir/LICENSE.LGPLv2.1" "$app/Contents/Resources/Licences/ffmpeg-LGPLv2.1.txt"
cp "$ffmpeg_dir/SOURCE.txt" "$app/Contents/Resources/Licences/ffmpeg-source.txt"

step "Checking that it runs on other people's Macs"
for binary in "$app/Contents/MacOS/Subly" "$app/Contents/MacOS/ffmpeg"; do
  [[ $(lipo -archs "$binary") == arm64 ]] || die "$binary isn't built for arm64"
  libraries=$(otool -L "$binary" | tail -n +2 | awk '{print $1}')
  foreign=$(grep -vE '^(/usr/lib/|/System/Library/)' <<<"$libraries" || true)
  [[ -z $foreign ]] || die "$binary needs libraries that only exist on this machine: $foreign"
  minimum=$(vtool -show-build "$binary" | awk '$1 == "minos" {print $2; exit}')
  [[ $minimum == "$MACOSX_DEPLOYMENT_TARGET" ]] || die "$binary needs macOS $minimum, not $MACOSX_DEPLOYMENT_TARGET"
  echo "ok  $binary (macOS $minimum+, system libraries only)"
done

step "Signing"
sign=(codesign --force --sign "$identity")
if [[ $identity == - ]]; then
  echo "No Developer ID, using an ad-hoc signature"
else
  sign+=(--options runtime --timestamp)
fi
# From the inside out: the app's signature covers the finished helper.
"${sign[@]}" --identifier app.subly.ffmpeg "$app/Contents/MacOS/ffmpeg"
"${sign[@]}" "$app"
codesign --verify --deep --strict --verbose=2 "$app"

step "Making Subly.dmg"
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
cp -R "$app" "$staging/"
ln -s /Applications "$staging/Applications"
# hdiutil now and then says "Resource busy" for no good reason.
for attempt in 1 2 3 4 5; do
  if hdiutil create -volname Subly -srcfolder "$staging" -fs HFS+ -format ULFO -ov dist/Subly.dmg; then
    break
  fi
  ((attempt < 5)) || die "hdiutil couldn't make the disk image"
  sleep $((attempt * 3))
done

if [[ $identity != - ]]; then
  codesign --force --sign "$identity" --timestamp dist/Subly.dmg
  if [[ -n ${NOTARY_APPLE_ID:-} && -n ${NOTARY_TEAM_ID:-} && -n ${NOTARY_PASSWORD:-} ]]; then
    step "Notarising"
    xcrun notarytool submit dist/Subly.dmg --wait \
      --apple-id "$NOTARY_APPLE_ID" --team-id "$NOTARY_TEAM_ID" --password "$NOTARY_PASSWORD"
    xcrun stapler staple dist/Subly.dmg
  fi
fi
(cd dist && shasum -a 256 Subly.dmg >Subly.dmg.sha256)

step "Done"
du -h "$app/Contents/MacOS/"* | sed "s|$app/Contents/MacOS/||"
du -sh "$app" dist/Subly.dmg
cat dist/Subly.dmg.sha256
