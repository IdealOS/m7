#!/bin/sh
# The device half of tools/pi-draw-bench, which copies it over and runs it as
#   sh draw-bench.sh DIR STAMP RUNS SUM KMS-PROBE-ARGS...
# Takes the display from the compositor, runs the bench RUNS times, writing each
# run's JSON to DIR/draw-bench/STAMP-runN.json, then gives the display back.
# tools/pi-bench runs it too, with BENCH=NAME (slug-bench, drag-bench...):
# DIR/bin/NAME, its results under DIR/NAME, and no JSON.
# BENCH_ENV is a space-separated list of NAME=VALUE (the wrappers' --env), exported
# before the bench starts. BENCH_TIMEOUT (seconds, default 1800) caps each run.
#
# It runs detached from ssh (setsid, nohup) and streams its output back, so a
# dropped connection can't strand the Pi on the bench's shell-only session.conf:
# the detached half gives the display back whenever it ends.
set -u
DIR="$1"
STAMP="$2"
RUNS="$3"
SUM="$4"
shift 4
ARGS="$*"
BENCH="${BENCH:-kms-probe}"
if [ -z "${BENCH_LOG:-}" ]; then
	log="/tmp/bench-run-$$.log"
	: >"$log"
	# shellcheck disable=SC2094 # BENCH_LOG only marks the detached half
	BENCH_LOG="$log" setsid nohup sh "$0" "$DIR" "$STAMP" "$RUNS" "$SUM" "$@" >"$log" 2>&1 </dev/null &
	child=$!
	tail -f "$log" &
	tailer=$!
	wait "$child"
	status=$?
	sleep 1
	kill "$tailer" 2>/dev/null
	rm -f "$log"
	exit "$status"
fi
export XDG_CACHE_HOME=/data/cache
for kv in ${BENCH_ENV:-}; do
	# shellcheck disable=SC2163 # kv is NAME=VALUE: export it as that
	export "$kv"
done
SAVED=
SWITCHED=
restart_session() {
	old=$(pidof session)
	[ -n "$old" ] && kill "$old"
	for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do
		sleep 0.5
		new=$(pidof session)
		[ -n "$new" ] && [ "$new" != "$old" ] && return 0
	done
	echo "warning: session did not restart" >&2
}
# shellcheck disable=SC2329 # run by the EXIT trap
restore() {
	[ -n "$SWITCHED" ] || return 0
	if [ -n "$SAVED" ]; then mv "$SAVED" /data/session.conf; else rm -f /data/session.conf; fi
	SWITCHED=
	restart_session
}
sampler=
trap '[ -n "$sampler" ] && kill "$sampler" 2>/dev/null; restore' EXIT
trap 'exit 130' INT TERM HUP

# A clock's rate in Hz, from debugfs: the firmware's clock (fw-clk-v3d on a Pi 4's
# 6.x kernel), or the older name.
clk_rate() {
	cat "/sys/kernel/debug/clk/fw-clk-$1/clk_rate" 2>/dev/null || cat "/sys/kernel/debug/clk/$1/clk_rate" 2>/dev/null
}

# While a run goes: the highest V3D and core clock seen, sampled every half second
# into $1 (the driver raises V3D's clock only while the GPU is busy).
sample_clocks() {
	v=0 c=0
	while :; do
		r=$(clk_rate v3d) && [ "$r" -gt "$v" ] && v=$r
		r=$(clk_rate core) && [ "$r" -gt "$c" ] && c=$r
		echo "v3d $((v / 1000000)) MHz, core $((c / 1000000)) MHz" >"$1"
		sleep 0.5
	done
}

# The device as the numbers were taken: clocks, temperature and throttling all move them.
# The image has no vcgencmd: the clocks come from debugfs, under-voltage from the
# Pi's hwmon alarm. Whatever a board lacks is left out.
state() {
	line="- $1:"
	t=$(cat /sys/class/thermal/thermal_zone0/temp 2>/dev/null) && line="$line $((t / 1000)).$((t % 1000 / 100)) C,"
	f=$(cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq 2>/dev/null) && line="$line cpu $((f / 1000)) MHz,"
	mount | grep -q debugfs || mount -t debugfs none /sys/kernel/debug 2>/dev/null
	for c in v3d core; do
		r=$(clk_rate $c) && line="$line $c $((r / 1000000)) MHz,"
	done
	for a in /sys/class/hwmon/hwmon*/in0_lcrit_alarm; do
		[ -r "$a" ] && line="$line under-voltage alarm $(cat "$a"),"
	done
	echo "$line load $(cut -d' ' -f1-3 /proc/loadavg)"
}

echo "# Drawing benchmarks ($BENCH)"
echo
echo "- $(date -u '+%Y-%m-%d %H:%M UTC'); $BENCH $SUM; $(uname -r); args: $ARGS"
[ -n "${BENCH_ENV:-}" ] && echo "- environment:${BENCH_ENV}"
f=/sys/devices/system/cpu/cpu0/cpufreq
[ -r $f/scaling_governor ] && echo "- cpu policy: $(cat $f/scaling_governor) governor, max $(($(cat $f/scaling_max_freq) / 1000)) MHz"
echo "- memory: $(grep -E '^(MemAvailable|CmaFree)' /proc/meminfo | tr -s ' ' | tr '\n' ' ')"
state "before"

if [ -f /data/session.conf ]; then
	SAVED="/data/session.conf.draw-bench"
	mv /data/session.conf "$SAVED"
fi
echo "shell always /bin/sh -l" >/data/session.conf
SWITCHED=1
restart_session
for _ in 1 2 3 4 5 6; do pidof compositor >/dev/null || break; sleep 0.5; done
pidof compositor >/dev/null && echo "warning: the compositor is still running; the bench can't take the display" >&2
# Anything else busy skews the numbers: say what's using the CPU.
echo "- busiest processes with the compositor stopped (%CPU, command):" \
	"$(top -bn1 2>/dev/null | sed -n '5,7p' | awk '{printf "%s %s; ", $7, $8}')"
echo

status=0
run=1
while [ "$run" -le "$RUNS" ]; do
	echo "# Run $run of $RUNS"
	echo
	mount | grep -q debugfs || mount -t debugfs none /sys/kernel/debug 2>/dev/null
	sample_clocks /tmp/bench-clocks &
	sampler=$!
	if [ "$BENCH" = kms-probe ]; then
		timeout -k 10 "${BENCH_TIMEOUT:-1800}" "$DIR/bin/kms-probe" "$@" --json "$DIR/draw-bench/$STAMP-run$run.json" 2>&1 || status=$?
	else
		timeout -k 10 "${BENCH_TIMEOUT:-1800}" "$DIR/bin/$BENCH" "$@" 2>&1 || status=$?
	fi
	kill "$sampler" 2>/dev/null
	wait "$sampler" 2>/dev/null
	sampler=
	[ "$status" = 143 ] && echo "run $run stopped after ${BENCH_TIMEOUT:-1800} s (BENCH_TIMEOUT)"
	echo
	[ -s /tmp/bench-clocks ] && echo "- highest clocks during run $run: $(cat /tmp/bench-clocks)"
	state "after run $run"
	echo
	run=$((run + 1))
done
exit "$status"
