#!/bin/sh
# cargo fuzz SUBCOMMAND ARGS..., built for this machine.
#
# cargo-fuzz builds for the target it was itself built for unless told, so a
# prebuilt static one (as CI installs) would build the fuzzers for musl, where
# the sanitizers don't work. This names the toolchain's own host instead.
set -eu
sub=$1
shift
host=$(rustc +nightly -vV | sed -n 's/^host: //p')
exec cargo +nightly fuzz "$sub" --target "$host" "$@"
