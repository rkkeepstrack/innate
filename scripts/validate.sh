#!/usr/bin/env bash
# Tests, bundles and runs both plugin formats through their validators.
# Needs clap-validator (cargo install --git https://github.com/free-audio/clap-validator)
# and pluginval (https://github.com/Tracktion/pluginval/releases); set PLUGINVAL to its binary.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo test --workspace
cargo xtask bundle innate --release

CLAP_VALIDATOR="${CLAP_VALIDATOR:-$HOME/.cargo/bin/clap-validator}"
clap_result="$("$CLAP_VALIDATOR" validate target/bundled/innate.clap | tail -1 | sed $'s/\x1b\\[[0-9;]*m//g')"
echo "$clap_result"
if [[ "$clap_result" != *", 0 failed"* ]]; then
  exit 1
fi

if [[ -n "${PLUGINVAL:-}" ]]; then
  "$PLUGINVAL" --strictness-level 5 --validate-in-process --validate "$PWD/target/bundled/innate.vst3" | tail -1
else
  echo "PLUGINVAL not set, VST3 not validated"
fi
