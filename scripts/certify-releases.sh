#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=4
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fetch_core() {
  local name=$1 version=$2 digest=$3
  curl --retry 3 -fsSL "https://packages.fhir.org/hl7.fhir.$name.core/$version" -o "$work/$name.tgz"
  echo "$digest  $work/$name.tgz" | sha256sum --check
  mkdir "$work/$name"
  tar -xzf "$work/$name.tgz" -C "$work/$name" --no-same-owner
}
fetch_core r4b 4.3.0 56ade6affa774053e8e514d480944568705d93d9252e264888ee224907fe40e7
fetch_core r5 5.0.0 74b27cd1bfce9e80eaceac431edf230b0945a443564fbf5512f82e5fa50a80d4
cargo build --locked --release --manifest-path crates/pack-builder/Cargo.toml
node scripts/certify-releases.mjs crates/pack-builder/target/release/pack-builder "${1:?pass the WASM file}" "$work/r4b" "$work/r5"
