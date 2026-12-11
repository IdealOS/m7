#!/bin/sh
# The interop check, both halves, in a temporary directory. Needs cargo and node.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp -d)
cargo run -q --release -p loro-interop -- "$out" write
(cd "$here/js" && npm install --silent --no-audit --no-fund >/dev/null && node check.mjs "$out")
cargo run -q --release -p loro-interop -- "$out" merge
rm -rf "$out"
