#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
: "${FHIRSMITH_REPO:?set to the Rust checkout}"
: "${FHIRSMITH_JS:?set to the pinned JS checkout}"
: "${SNOMED_EDITION:?set to the SQLite SNOMED edition beside its .words file}"
: "${LOINC_EDITION:?set to the SQLite LOINC edition beside its .words file}"
: "${TX055_TEXT_OUT:?set to a fresh disk-backed output directory}"
mkdir -p "$TX055_TEXT_OUT"
TX055_TEXT_OUT="$(cd "$TX055_TEXT_OUT" && pwd)"
export TX055_TEXT_OUT
export FHIRSMITH_REPO="$(cd "$FHIRSMITH_REPO" && pwd)"
export FHIRSMITH_JS="$(cd "$FHIRSMITH_JS" && pwd)"
export SNOMED_EDITION="$(realpath -s "$SNOMED_EDITION")"
export LOINC_EDITION="$(realpath -s "$LOINC_EDITION")"
export TMPDIR="$TX055_TEXT_OUT/tmp"
mkdir -p "$TMPDIR"
pinned=64d98f7
for arm in baseline prototype global; do
    var="${arm^^}_BINARY"
    if [ -n "${!var:-}" ]; then continue; fi
    source_dir="$TX055_TEXT_OUT/source-$arm"
    mkdir -p "$source_dir"
    git -C "$FHIRSMITH_REPO" archive "$pinned" Cargo.toml Cargo.lock src data/currency-states.json | tar -x -C "$source_dir"
    case "$arm" in
      prototype) (cd "$source_dir" && patch -s -p1 < "$here/selection.patch") ;;
      global) (cd "$source_dir" && patch -s -p1 < "$here/global-first.patch") ;;
    esac
    CARGO_TARGET_DIR="$TX055_TEXT_OUT/target" cargo build --release --locked --manifest-path "$source_dir/Cargo.toml" --bin fhirsmith-next
    cp "$TX055_TEXT_OUT/target/release/fhirsmith-next" "$TX055_TEXT_OUT/$arm"
    export "$var=$TX055_TEXT_OUT/$arm"
done
"${NODE24:-node}" "$here/oracle.cjs"
python3 "$here/run_http.py" --verify --reps 0
python3 "$here/run_http.py"
python3 "$here/summary.py"
python3 "$here/aggregate.py"
