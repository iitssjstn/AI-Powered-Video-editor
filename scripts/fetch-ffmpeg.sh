#!/usr/bin/env bash
# Downloads FFmpeg for the installer into desktop/bundle/ffmpeg and checks its checksum.
# Usage: fetch-ffmpeg.sh windows|linux     (needs the GitHub CLI, logged in)
set -euo pipefail
case "$1" in
  windows) pattern='^ffmpeg-n[0-9.]+-latest-win64-gpl-shared-[0-9.]+\.zip$' ;;
  linux) pattern='^ffmpeg-n[0-9.]+-latest-linux64-gpl-[0-9.]+\.tar\.xz$' ;;
  *) echo "choose windows or linux" >&2; exit 1 ;;
esac
repo=BtbN/FFmpeg-Builds
out="$(cd "$(dirname "$0")/.." && pwd)/desktop/bundle/ffmpeg"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# The newest stable branch, not the development version.
name="$(gh api "repos/$repo/releases/tags/latest" --jq '.assets[].name' | tr -d '\r' | grep -E "$pattern" | sort -V | tail -1)"
echo "Using $name"
gh release download latest --repo "$repo" --pattern "$name" --pattern checksums.sha256 --dir "$work"
(cd "$work" && grep -F "$name" checksums.sha256 | tr -d '\r' | sha256sum -c -)
mkdir -p "$work/x" "$out"
case "$name" in
  # Windows runners have no unzip.
  *.zip) python -m zipfile -e "$work/$name" "$work/x" ;;
  *) tar xJf "$work/$name" -C "$work/x" ;;
esac
root="$(ls -d "$work"/x/*/)"
rm -f "$root"/bin/ffplay*
cp "$root"/bin/* "$out/"
cp "$root"/LICENSE* "$out/"
ls -la "$out"
