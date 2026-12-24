#!/bin/sh
# Install the standalone CLI without npm.
set -eu
if ! command -v node >/dev/null 2>&1 || ! node -e 'process.exit(Number(process.versions.node.split(".")[0]) >= 22 ? 0 : 1)'; then
  echo 'Please install Node.js 22 or newer before installing fhirpack.' >&2
  exit 1
fi
bin=${FHIRPACK_BIN_DIR:-"$HOME/.local/bin"}
mkdir -p "$bin"
tmp=$(mktemp -d "$bin/.fhirpack.XXXXXX")
trap 'rm -f "$tmp/fhirpack.mjs" "$tmp/fhirpack"; rmdir "$tmp"' 0
curl -fsSL --proto '=https' https://packs.fhir.me/fhirpack.mjs -o "$tmp/fhirpack.mjs"
test -s "$tmp/fhirpack.mjs"
node --check "$tmp/fhirpack.mjs"
chmod +x "$tmp/fhirpack.mjs"
# Keep the .mjs extension for Node versions without automatic ESM detection.
ln -s fhirpack.mjs "$tmp/fhirpack"
mv -f "$tmp/fhirpack.mjs" "$bin/fhirpack.mjs"
mv -f "$tmp/fhirpack" "$bin/fhirpack"
printf 'Installed %s/fhirpack. Try fhirpack --help\n' "$bin"
case ":$PATH:" in
  *":$bin:"*) ;;
  *) printf 'Add this directory to your PATH with\n  export PATH="%s:$PATH"\n' "$bin" ;;
esac
