#!/usr/bin/env bash
#
# Builds the small ffmpeg that ships inside Subly.app.
#
#   scripts/build-ffmpeg.sh [output-dir]      default: target/ffmpeg
#
# It can do one job: read the sound out of any common video or audio file.
# There are no video decoders, no network code and no third-party libraries,
# which keeps it a few megabytes and under the LGPL.
#
# FFMPEG_TARBALL=/path/to/ffmpeg-x.tar.xz skips the download (it is still
# checked). JOBS sets how many compilers run at once.
#
# Also works on Linux, to try out changes to the list below.
set -euo pipefail

VERSION=8.0.1
# sha256 of the upstream release. Checked against FFmpeg's own signature,
# key FCF9 86EA 15E6 E293 A564 4F10 B432 2F04 D676 58D8.
SHA256=05ee0b03119b45c0bdb4df654b96802e909e0a752f72e4fe3794f487229e5a41
SOURCES=(
  "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
  # The same file, byte for byte, in case ffmpeg.org is down.
  "https://archive.ubuntu.com/ubuntu/pool/universe/f/ffmpeg/ffmpeg_$VERSION.orig.tar.xz"
)
MACOS_MIN="${MACOSX_DEPLOYMENT_TARGET:-13.0}"

# Containers
DEMUXERS=(
  mov matroska avi mpegts mpegps flv live_flv asf asf_o rm mxf nut nsv wtv dv gxf dhav
  mp3 aac loas ac3 eac3 dts dtshd truehd mlp flac ogg wav w64 aiff caf au voc
  amr amrnb amrwb ape tta wv mpc mpc8 oma dsf iff xwma
  # Bare video streams. MPEG files don't always say what a stream is, and
  # without these ffmpeg takes the picture for a second, broken sound track.
  mpegvideo m4v h264 hevc vvc evc av1 obu vc1 cavsvideo dirac
  dvbsub dvbtxt
)
# Sound formats
DECODERS=(
  aac aac_latm ac3 eac3 dca mlp truehd
  mp1 mp1float mp2 mp2float mp3 mp3float mp3adu mp3adufloat mp3on4 mp3on4float
  opus vorbis flac alac als ape tta wavpack mpc7 mpc8 speex
  wmav1 wmav2 wmapro wmalossless wmavoice
  amrnb amrwb gsm gsm_ms g723_1 g729 qcelp nellymoser
  cook sipr ra_144 ra_288 atrac1 atrac3 atrac3al atrac3p atrac3pal
  mace3 mace6 qdm2 qdmc s302m dsd_lsbf dsd_msbf dsd_lsbf_planar dsd_msbf_planar
  'pcm_*'
  adpcm_ms adpcm_ima_wav adpcm_ima_qt adpcm_swf adpcm_yamaha adpcm_ct
  adpcm_g722 adpcm_g726 adpcm_g726le
)
# The video parsers decode nothing. They let ffmpeg skip past the picture
# quickly when it opens a file.
PARSERS=(
  aac aac_latm ac3 amr cook dca flac g723_1 g729 gsm mlp mpegaudio opus sipr vorbis
  av1 h264 hevc mpeg4video mpegvideo vc1 vp8 vp9
)
# trim, null and so on are switched on by the ffmpeg program itself.
FILTERS=(aresample aformat anull atrim pan)

die() { echo "build-ffmpeg: $*" >&2; exit 1; }

join() { local IFS=,; echo "$*"; }

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/target/ffmpeg}
mkdir -p "$out"
out=$(cd "$out" && pwd)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

tarball=${FFMPEG_TARBALL:-}
if [[ -z $tarball ]]; then
  tarball=$work/ffmpeg.tar.xz
  for url in "${SOURCES[@]}"; do
    echo "Downloading $url"
    if curl -fsSL --retry 3 --connect-timeout 20 -o "$tarball" "$url" && [[ $(sha256 "$tarball") == "$SHA256" ]]; then
      break
    fi
    rm -f "$tarball"
  done
  [[ -f $tarball ]] || die "couldn't download a copy that matches the expected checksum"
fi
[[ $(sha256 "$tarball") == "$SHA256" ]] || die "$tarball is not the pinned ffmpeg $VERSION release"

mkdir "$work/src"
tar -xJf "$tarball" -C "$work/src" --strip-components=1

# shellcheck disable=SC2054  # commas are ffmpeg's own list syntax
flags=(
  --prefix=/usr/local       # never installed; a fixed value keeps builds identical
  --disable-everything
  --disable-autodetect      # nothing from Homebrew can sneak in
  --disable-shared --enable-static --enable-pthreads
  --disable-debug --disable-doc
  --disable-ffplay --disable-ffprobe
  --disable-avdevice --disable-swscale --disable-network
  --enable-zlib             # part of macOS; some .mov and .mkv headers need it
  --enable-swresample
  --enable-protocol=file,pipe
  --enable-demuxer="$(join "${DEMUXERS[@]}")"
  --enable-decoder="$(join "${DECODERS[@]}")"
  --enable-parser="$(join "${PARSERS[@]}")"
  --enable-filter="$(join "${FILTERS[@]}")"
  --enable-encoder=pcm_s16le
  --enable-muxer=pcm_s16le,wav,null
)
case $(uname -s) in
  Darwin)
    [[ $(uname -m) == arm64 ]] || die "Subly is built on, and for, Apple Silicon"
    flags+=(
      --cc=clang --arch=arm64
      --extra-cflags="-mmacosx-version-min=$MACOS_MIN"
      --extra-ldflags="-mmacosx-version-min=$MACOS_MIN"
    )
    jobs=${JOBS:-$(sysctl -n hw.ncpu)}
    ;;
  *) jobs=${JOBS:-$(nproc)} ;;
esac

cd "$work/src"
echo "Configuring ffmpeg $VERSION"
if ! ./configure "${flags[@]}" >"$work/configure.log" 2>&1; then
  tail -30 "$work/configure.log" ffbuild/config.log >&2 || true
  die "configure failed"
fi
# configure only warns about a misspelt name, and the format would be missing.
if grep -iE 'did not match anything|unknown (option|component)' "$work/configure.log" >&2; then
  die "a component in the lists above doesn't exist in ffmpeg $VERSION"
fi
grep -q '^License: LGPL version 2.1 or later' "$work/configure.log" || die "the licence is no longer plain LGPL"

echo "Compiling"
make -j"$jobs" ffmpeg >"$work/make.log" 2>&1 || { tail -40 "$work/make.log" >&2; die "compiling failed"; }

install -m 755 ffmpeg "$out/ffmpeg"
strip "$out/ffmpeg" 2>/dev/null || true
cp COPYING.LGPLv2.1 "$out/LICENSE.LGPLv2.1"
{
  echo "This is ffmpeg $VERSION, unmodified, licensed under the LGPL 2.1 or later."
  echo "Source: ${SOURCES[0]}"
  echo "sha256: $SHA256"
  echo
  echo "Configured with:"
  printf '  %s\n' "${flags[@]}"
} >"$out/SOURCE.txt"

# The two things Subly asks of it: describe a file, and stream its sound.
printf 'RIFF\x24\x7d\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x40\x1f\x00\x00\x80\x3e\x00\x00\x02\x00\x10\x00data\x00\x7d\x00\x00' >"$work/second.wav"
head -c 32000 /dev/zero | tr '\0' '\1' >>"$work/second.wav"
# (Describing always "fails" with exit code 1, since no output file is given.)
description=$("$out/ffmpeg" -hide_banner -nostdin -i "$work/second.wav" 2>&1 || true)
[[ $description == *'Audio: pcm_s16le'* ]] || die "the finished ffmpeg can't describe a file: $description"
bytes=$("$out/ffmpeg" -hide_banner -nostdin -v error -i "$work/second.wav" -map 0:0 -vn -sn -dn \
  -af aresample=async=1:first_pts=0 -ac 1 -ar 16000 -f s16le pipe:1 | wc -c)
((bytes >= 60000 && bytes <= 68000)) || die "the finished ffmpeg gave $bytes bytes for 2 s of sound, expected about 64000"

echo "Built $out/ffmpeg ($(du -h "$out/ffmpeg" | cut -f1 | tr -d ' '))"
