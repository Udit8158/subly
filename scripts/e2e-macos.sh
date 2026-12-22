#!/usr/bin/env bash
#
# Subtitles a short Japanese clip for real: this Mac's own voice reads it out,
# the finished app's audio reader opens it, and Whisper listens on the GPU.
# Only the translation is a stand-in, so no OpenAI key is needed.
#
#   scripts/e2e-macos.sh [dist/Subly.app]
#
# SUBLY_TEST_MODEL picks the model (default: turbo). It is downloaded the way
# the app does it, into a temporary folder.
set -euo pipefail

cd "$(dirname "$0")/.."
app=$(cd "${1:-dist/Subly.app}" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

voices=$(say -v '?')
if [[ $voices != *Kyoko* ]]; then
  echo "This Mac has no Japanese voice (Kyoko), so there is nothing to listen to. Skipped."
  exit 0
fi
# The pauses check that silence is cut out and the times still come out right.
say -v Kyoko -o "$work/clip.m4a" --data-format=aac \
  "おはようございます。今日はとてもいい天気ですね。[[slnc 9000]]来月、京都に引っ越すことになりました。[[slnc 14000]]駅前の食堂で、一緒に昼ご飯を食べませんか。"
"$app/Contents/MacOS/ffmpeg" -hide_banner -nostdin -i "$work/clip.m4a" 2>&1 | grep -E 'Duration|Audio' || true

export MACOSX_DEPLOYMENT_TARGET=13.0 CMAKE_OSX_DEPLOYMENT_TARGET=13.0 GGML_NATIVE=OFF
SUBLY_HOME="$work/home" \
SUBLY_FFMPEG="$app/Contents/MacOS/ffmpeg" \
SUBLY_TEST_VIDEO="$work/clip.m4a" \
SUBLY_TEST_MODEL="${SUBLY_TEST_MODEL:-turbo}" \
SUBLY_TEST_EXPECT="天気,京都,食堂" \
  cargo test --release --locked --target aarch64-apple-darwin -p subly-core --test end_to_end -- --nocapture
