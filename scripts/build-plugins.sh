#!/usr/bin/env bash
# Builds the plugin sources in plugins/ into WebAssembly components and
# copies them where the app's examples and tests read them:
#   docs/examples/plugins/text-tools.wasm
#   crates/flow-plugins/tests/fixtures/{misbehave,bad-descriptor}.wasm
# Needs the wasm32-unknown-unknown target and wasm-tools:
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-tools   # or: brew install wasm-tools
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/plugins/target}"
cargo build --manifest-path "$root/plugins/Cargo.toml" --release --target wasm32-unknown-unknown
out="$target/wasm32-unknown-unknown/release"
component() {
  wasm-tools component new "$out/$1.wasm" -o "$2"
  wasm-tools validate --features component-model "$2"
  echo "$2 ($(wc -c < "$2" | tr -d ' ') bytes)"
}
mkdir -p "$root/docs/examples/plugins" "$root/crates/flow-plugins/tests/fixtures"
component text_tools "$root/docs/examples/plugins/text-tools.wasm"
component misbehave "$root/crates/flow-plugins/tests/fixtures/misbehave.wasm"
component bad_descriptor "$root/crates/flow-plugins/tests/fixtures/bad-descriptor.wasm"
