#!/bin/sh
# The device half of tools/pi-latency, which copies it over and runs it as
#   sh pi-latency.sh DIR [PART...]
# with input-bench and store-bench in DIR/bin. Prints what tools/pi-metrics.ts reads.
# Changes nothing of the person's: the database is only read, store-bench fills a
# database of its own under DIR and deletes it, and the app opened here is closed.
set -u
DIR="$1"
shift
PARTS="${*:-bus db store input}"
O=/opt/idealos/bin/osctl
APP=org.idealos.gallery
LOG=/data/log/session.log
TRACE=/sys/kernel/tracing
WORK="$DIR/latency"
mkdir -p "$WORK"
uinput=
opened=
traced=
# shellcheck disable=SC2329 # run by the EXIT trap
clean_up() {
	[ -n "$traced" ] && { echo 0 >$TRACE/tracing_on; echo 0 >$TRACE/events/drm/drm_vblank_event_delivered/enable; echo >$TRACE/trace; }
	[ -n "$opened" ] && $O app stop $APP >/dev/null
	[ -n "$uinput" ] && rmmod uinput 2>/dev/null
	rm -rf "$WORK"
}
trap clean_up EXIT
trap 'exit 130' INT TERM HUP

# shellcheck disable=SC3028 # the image's ash has it
now_us() { t=$EPOCHREALTIME; echo "${t%.*}${t#*.}"; }
# timed NAME COMMAND...: "TIME NAME MS", with osctl's own start in it (about 7 ms).
timed() {
	name="$1"
	shift
	a=$(now_us)
	"$@" >"$WORK/out" 2>"$WORK/err" || { echo "FAILED $name: $(head -c 200 "$WORK/err")"; return 0; }
	b=$(now_us)
	echo "TIME $name $(((b - a) / 1000)).$(printf %03d $(((b - a) % 1000)))"
}
query() { $O bus call db query "$1" --timeout 60000; }
memory_of() { awk -v k="$2:" '$1 == k { print $2 }' "/proc/$1/status"; }

bus() {
	echo "## Bus"
	for size in 64 32768; do $O bus bench --seconds 2 --size $size; done
}

db() {
	echo "## Database"
	# While `usage` counts every document; its first run after dbd starts is the slow one.
	$O bus call db usage '{}' --timeout 120000 >/dev/null 2>&1 &
	usage=$!
	sleep 0.1
	n=0
	while [ $n -lt 10 ]; do timed behind_usage query '{"type":"Setting","limit":10}'; n=$((n + 1)); done
	wait $usage
	newest='"type":"Email","orderBy":[["date","desc"]]'
	n=0
	while [ $n -lt 10 ]; do timed newest50 query "{$newest,\"limit\":50}"; n=$((n + 1)); done
	echo "BYTES newest50 $(wc -c <"$WORK/out")"
	n=0
	while [ $n -lt 10 ]; do
		timed newest50_fields query "{$newest,\"limit\":50,\"fields\":[\"subject\",\"from\",\"date\",\"read\",\"threadId\",\"labels\"]}"
		n=$((n + 1))
	done
	# dbd's highest resident set during a query for 200 whole emails: writing 5 to
	# clear_refs starts VmHWM again from now. A mailbox with big ones is refused, as
	# more than a message holds, which mustn't cost memory either (#1267).
	pid=$(pidof dbd)
	if echo 5 >"/proc/$pid/clear_refs"; then
		if query "{$newest,\"limit\":200}" >/dev/null 2>"$WORK/err" || grep -q limit_exceeded "$WORK/err"; then
			echo "KIB email200_peak $(memory_of "$pid" VmHWM)"
		else
			echo "FAILED email200: $(head -c 200 "$WORK/err")"
		fi
	fi
}

store() {
	echo "## Store"
	"$DIR/bin/store-bench" --docs 2000 --dir "$WORK/store"
	rm -rf "$WORK/store"
}

# The app's window: X Y W H.
rect() {
	# shellcheck disable=SC2046 # four numbers
	set -- $($O inspect tree --app $APP | head -n 1 | sed -n 's/.*) \(-*[0-9]*\),\(-*[0-9]*\) \([0-9]*\)×\([0-9]*\).*/\1 \2 \3 \4/p')
	[ $# = 4 ] || return 1
	X=$1 Y=$2 W=$3 H=$4
}

# Whether anyone touches the mouse or the keyboard within ten seconds. Counts events,
# and doesn't look at what they are.
someone_there() {
	for dev in /dev/input/event*; do timeout 10 cat "$dev" 2>/dev/null | wc -c >"$WORK/seen-${dev##*/}" & done
	wait
	cat "$WORK"/seen-* | awk '{ n += $1 } END { exit n == 0 }'
}

input() {
	echo "## Input"
	someone_there && { echo "FAILED input: someone is using the mouse or keyboard"; return 0; }
	SCREEN=$(sed -n 's/.* kms: .* at \([0-9]*x[0-9]*\) @ .*/\1/p' $LOG | tail -n 1)
	[ -n "$SCREEN" ] || { echo "FAILED input: no screen size in $LOG"; return 0; }
	$O app list | grep "^$APP " | grep -q running && { echo "FAILED input: $APP is in use"; return 0; }
	[ -e /dev/uinput ] || { modprobe uinput && uinput=1; }
	# The pointer wakes the display if it's asleep, before anything is timed.
	"$DIR/bin/input-bench" "$SCREEN" drag:20,1000,40,1000,100 wait:2000
	$O app launch $APP >/dev/null && opened=1
	sleep 5
	rect || { echo "FAILED input: no window"; return 0; }
	lines=$(wc -l <$LOG)
	x=$((X + W / 2)) y=$((Y + 12))
	"$DIR/bin/input-bench" "$SCREEN" wait:500 \
		"drag:$x,$y,$((x - 300)),$((y + 150)),2000" wait:1000 \
		"drag:$x,$y,$((x - 300)),$((y + 150)),2000" wait:1000 \
		"drag:$((X + W - 2)),$((Y + H - 2)),$((X + W - 250)),$((Y + H - 200)),2000" wait:1000 \
		"drag:$((X + W - 2)),$((Y + H - 2)),$((X + W - 250)),$((Y + H - 200)),2000" wait:1000
	tail -n +$((lines + 1)) $LOG | grep -E 'drag \((move|resize)\)'
	# A step of the wheel after a second's stillness, when the GPU may have gone to
	# sleep (#1238), to the flip that shows it. Not a whole second: something on the
	# desktop redraws once a second, and would land at the same point of every step.
	mount | grep -q " $TRACE " || mount -t tracefs nodev $TRACE
	traced=1
	echo 0 >$TRACE/tracing_on
	echo nop >$TRACE/current_tracer
	echo mono >$TRACE/trace_clock
	echo >$TRACE/trace
	echo 1 >$TRACE/events/drm/drm_vblank_event_delivered/enable
	echo 1 >$TRACE/tracing_on
	"$DIR/bin/input-bench" "$SCREEN" "scroll:$x,$((Y + H / 2)),20,1070" wait:500
	echo 0 >$TRACE/tracing_on
	grep -E 'input-bench: scroll|drm_vblank_event_delivered' $TRACE/trace
}

for part in $PARTS; do
	case "$part" in bus | db | store | input) "$part"; echo ;; *) echo "pi-latency: no part $part"; exit 2 ;; esac
done
