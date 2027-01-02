#!/usr/bin/env bash
# Puts llama.cpp, which runs Cutline's own model, and that model into desktop/bundle.
# Usage: fetch-llama.sh windows|linux
set -euo pipefail
tag=b13895
case "$1" in
  windows) name="llama-$tag-bin-win-vulkan-x64.zip" sha=6ac73346eb5f5f1b561ea5e15e33f1db6199ea00d85c093d8ba399024a752c40 ;;
  linux) name="llama-$tag-bin-ubuntu-vulkan-x64.tar.gz" sha=f17b1e82308365ed0a097a7737816b80e0fde820843edd4412f9ae25b11dee75 ;;
  *) echo "choose windows or linux" >&2; exit 1 ;;
esac
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/desktop/bundle/llama"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 5 --retry-all-errors -o "$work/$name" "https://github.com/ggml-org/llama.cpp/releases/download/$tag/$name"
(cd "$work" && echo "$sha  $name" | sha256sum -c -)
mkdir -p "$work/x" "$out" "$root/desktop/bundle/editor"
case "$name" in
  *.zip) python -m zipfile -e "$work/$name" "$work/x"; from="$work/x" ;;
  *) tar xzf "$work/$name" -C "$work/x"; from="$work/x/llama-$tag" ;;
esac
# Only the server and what it loads. Links become files: an installer does not keep them.
for f in "$from"/llama-server "$from"/llama-server.exe "$from"/*.dll "$from"/*.so "$from"/*.so.[0-9] "$from"/LICENSE*; do
  case "$(basename "$f")" in
    *-rpc.* | *bench* | *perplexity* | *quantize* | *completion* | *fit-params* | *cli-impl*) continue ;;
  esac
  if [ -e "$f" ]; then cp -L "$f" "$out/"; fi
done
cp "$root/models/cutline-editor.gguf" "$root/models/cutline-taste.npz" "$root/desktop/bundle/editor/"
du -sh "$out"
