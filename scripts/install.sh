#!/usr/bin/env bash
# Copies the bundled plugins into the user's plugin folders (macOS and Linux).
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(uname)" == "Darwin" ]]; then
  clap="$HOME/Library/Audio/Plug-Ins/CLAP"
  vst3="$HOME/Library/Audio/Plug-Ins/VST3"
else
  clap="$HOME/.clap"
  vst3="$HOME/.vst3"
fi

if [[ ! -e target/bundled/innate.clap || ! -e target/bundled/innate.vst3 ]]; then
  echo "nothing to install, run: cargo xtask bundle innate --release" >&2
  exit 1
fi

mkdir -p "$clap" "$vst3"
rm -rf "$clap/innate.clap" "$vst3/innate.vst3"
cp -R target/bundled/innate.clap "$clap/"
cp -R target/bundled/innate.vst3 "$vst3/"
echo "installed to $clap and $vst3"
