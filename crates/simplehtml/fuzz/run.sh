#!/bin/sh
# Fuzzes TARGET for SECONDS, seeded from the test corpus and the regressions
# (seed.sh), with the dictionary and each target's longest input: what
# `make fuzz`, CI and the nightly run all use. Exits non-zero on a crash,
# whose input libFuzzer leaves in artifacts/TARGET/. More libFuzzer flags
# can follow.
#
#     ./run.sh email 300
set -eu
[ $# -ge 2 ] || { echo "usage: $0 TARGET SECONDS [LIBFUZZER FLAGS...]" >&2; exit 2; }
target=$1 seconds=$2
shift 2
case $target in
    normalize) max_len=131072 ;; # whole pages
    css) max_len=16384 ;;
    layout_doc | email | resize) max_len=4096 ;; # choices, not text: plenty
    *) echo "no target $target" >&2; exit 2 ;;
esac
here=$(cd "$(dirname "$0")" && pwd)
"$here/seed.sh"
cd "$here"
exec "$here/fuzz.sh" run "$target" -- -max_total_time="$seconds" -max_len="$max_len" \
    -dict=html.dict -timeout=10 -rss_limit_mb=3072 -print_final_stats=1 "$@"
