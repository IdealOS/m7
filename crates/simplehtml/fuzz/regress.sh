#!/bin/sh
# Keeps a fuzz crash as a regression test: runs TARGET on ARTIFACT with
# FUZZ_SAVE set, which writes the input as ../tests/regressions/NAME.html (a
# page) or NAME.tree.json (a tree, from layout_doc), with the widths it was
# found at. tests/regressions.rs then checks it on every `cargo test`.
#
#     ./regress.sh email artifacts/email/minimized-from-… negative-body-margin
set -eu
[ $# -eq 3 ] || { echo "usage: $0 TARGET ARTIFACT NAME" >&2; exit 2; }
target=$1 name=$3
artifact=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
here=$(cd "$(dirname "$0")" && pwd)
case $target in
    layout_doc | resize) out="$here/../tests/regressions/$name.tree.json" ;;
    normalize | css | email) out="$here/../tests/regressions/$name.html" ;;
    *) echo "no target $target" >&2; exit 2 ;;
esac
# The input still crashes until it's fixed: the run's own result doesn't matter.
(cd "$here" && FUZZ_SAVE="$out" "$here/fuzz.sh" run "$target" "$artifact" > /dev/null 2>&1) || true
[ -s "$out" ] || { echo "$target wrote nothing for $artifact" >&2; exit 1; }
echo "wrote $out"
