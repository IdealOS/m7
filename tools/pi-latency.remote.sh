#!/bin/sh
# The device half of tools/pi-latency, which copies it over and runs it as
#   sh pi-latency.sh DIR [PART...]
# with input-bench and store-bench in DIR/bin. Prints what tools/pi-metrics.ts reads.
# Changes nothing of the person's: the database is only read, store-bench fills a
# database of its own under DIR and deletes it, and the app opened here is closed.
set -u
DIR="$1"
shift
PARTS="${*:-bus db store stress input}"
O=/opt/idealos/bin/osctl
APP=org.idealos.gallery
LOG=/data/log/session.log
TRACE=/sys/kernel/tracing
WORK="$DIR/latency"
mkdir -p "$WORK"
uinput=
opened=
traced=
load=
filled=
# Stop what a stress case started: its processes, a stopped app, memory held.
stop_load() {
	for p in $load; do kill -CONT "$p" 2>/dev/null; kill "$p" 2>/dev/null; done
	load=
	# shellcheck disable=SC2086 # two paths
	[ -n "$filled" ] && rm -f $filled
	filled=
}
# shellcheck disable=SC2329 # run by the EXIT trap
clean_up() {
	[ -n "$traced" ] && { echo 0 >$TRACE/tracing_on; echo 0 >$TRACE/events/drm/drm_vblank_event_delivered/enable; echo >$TRACE/trace; }
	stop_load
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

# Two drags of the gallery (a move and a resize) under the load that's running,
# printed as "STRESS CASE drag (...)" for tools/pi-metrics.ts.
stress_drags() {
	rect || { echo "FAILED stress $1: no window"; return 0; }
	lines=$(wc -l <$LOG)
	x=$((X + W / 2)) y=$((Y + 12))
	# Above everything else: the pointer's own timing mustn't be what's measured.
	nice -n -20 "$DIR/bin/input-bench" "$SCREEN" wait:500 \
		"drag:$x,$y,$((x - 300)),$((y + 150)),2000" wait:1000 \
		"drag:$((X + W - 2)),$((Y + H - 2)),$((X + W - 250)),$((Y + H - 200)),2000" wait:1000
	found=$(tail -n +$((lines + 1)) $LOG | grep -E 'drag \((move|resize)\)' | sed "s/.*drag (/STRESS $1 drag (/")
	# No line at all is a desktop that didn't draw the drag: the worst result.
	if [ -n "$found" ]; then echo "$found"; else echo "FAILED stress $1: the drags were never drawn"; fi
}

stress() {
	echo "## Stress"
	someone_there && { echo "FAILED stress: someone is using the mouse or keyboard"; return 0; }
	SCREEN=$(sed -n 's/.* kms: .* at \([0-9]*x[0-9]*\) @ .*/\1/p' $LOG | tail -n 1)
	[ -n "$SCREEN" ] || { echo "FAILED stress: no screen size in $LOG"; return 0; }
	$O app list | grep "^$APP " | grep -q running && { echo "FAILED stress: $APP is in use"; return 0; }
	[ -e /dev/uinput ] || { modprobe uinput && uinput=1; }
	"$DIR/bin/input-bench" "$SCREEN" drag:20,1000,40,1000,100 wait:2000
	$O app launch $APP >/dev/null && opened=1
	sleep 5

	# Busy loops, three for each core.
	n=0
	while [ $n -lt 12 ]; do
		sh -c 'while :; do :; done' &
		load="$load $!"
		n=$((n + 1))
	done
	sleep 2
	stress_drags busy
	stop_load

	# An app that floods the compositor with commits.
	/opt/idealos/bin/app-host --source "$DIR/stress/apps/flood" >"$WORK/flood.log" 2>&1 &
	load="$load $!"
	sleep 6
	stress_drags flood
	# Another program's request, behind the flood's.
	timed stress_flood_other $O bus call compositor screen '{}' --timeout 20000
	grep 'commits/s' "$WORK/flood.log" | tail -n 1 | sed 's/.*flood: /STRESS flood sent /'
	stop_load
	sleep 2

	# Memory nearly used up: files in memory (random, so they don't pack away) that
	# leave 150 MB, short of what would have the kernel stop a program. Two places,
	# since each holds half of memory at most.
	available=$(awk '/MemAvailable/ { print int($2 / 1024) }' /proc/meminfo)
	hold=$((available - 150))
	if [ "$hold" -gt 100 ] && mount | grep -q ' /tmp type tmpfs' && mount | grep -q ' /dev/shm type tmpfs'; then
		filled="/tmp/pi-latency-stress-fill /dev/shm/pi-latency-stress-fill"
		first=$((hold < 800 ? hold : 800))
		dd if=/dev/urandom of=/tmp/pi-latency-stress-fill bs=1M count=$first 2>/dev/null
		[ "$hold" -gt 800 ] && dd if=/dev/urandom of=/dev/shm/pi-latency-stress-fill bs=1M count=$((hold - 800 < 800 ? hold - 800 : 800)) 2>/dev/null
		echo "STRESS memory left $(awk '/MemAvailable/ { print int($2 / 1024) }' /proc/meminfo) MB of $available available"
		stress_drags memory
	else
		echo "FAILED stress memory: $available MB available, or /tmp and /dev/shm aren't in memory"
	fi
	stop_load
	sleep 2

	# The window's own app stopped: the compositor moves and resizes it without it.
	for p in $(pidof app-host); do
		grep -q "$APP" "/proc/$p/cmdline" 2>/dev/null && { kill -STOP "$p"; load="$load $p"; }
	done
	if [ -n "$load" ]; then stress_drags stopped; else echo "FAILED stress stopped: no process for $APP"; fi
	# Only woken, not ended: stop_load would end it.
	for p in $load; do kill -CONT "$p" 2>/dev/null; done
	load=
	# Closed again, for the part after this one.
	$O app stop $APP >/dev/null && opened=
	sleep 2
}

for part in $PARTS; do
	case "$part" in bus | db | store | stress | input) "$part"; echo ;; *) echo "pi-latency: no part $part"; exit 2 ;; esac
done
