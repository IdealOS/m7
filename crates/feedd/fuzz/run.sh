#!/bin/sh
# Fuzzes TARGET (feed or article) for SECONDS, seeded from seeds/TARGET, with
# nightly Rust and cargo-fuzz. Exits non-zero on a crash, whose input
# libFuzzer leaves in artifacts/TARGET/.
#
#     crates/feedd/fuzz/run.sh feed 300
set -eu
[ $# -ge 2 ] || { echo "usage: $0 TARGET SECONDS [LIBFUZZER FLAGS...]" >&2; exit 2; }
target=$1 seconds=$2
shift 2
case $target in
    feed | article) ;;
    *) echo "no target $target" >&2; exit 2 ;;
esac
cd "$(dirname "$0")"
mkdir -p "corpus/$target"
# cargo-fuzz builds for the target it was itself built for unless told; a
# prebuilt static one would build for musl, where the sanitizers don't work.
host=$(rustc +nightly -vV | sed -n 's/^host: //p')
exec cargo +nightly fuzz run --target "$host" "$target" "corpus/$target" "seeds/$target" -- \
    -max_total_time="$seconds" -max_len=262144 -timeout=15 -rss_limit_mb=2048 -print_final_stats=1 "$@"
