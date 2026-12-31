#!/bin/sh
# The VM's side of tools/kms-smoke: run as root there, it starts a session of its
# own (busd, permd, dbd, the compositor on a pretend display and one app), drives it
# and prints what it saw. Usage: kms-smoke.remote.sh BIN_DIR SOURCE_DIR OUT_DIR
set -eu
BIN="$1"
SRC="$2"
OUT="$3"
W=1024
H=768

[ -e /dev/uinput ] || modprobe uinput
# With a cursor plane, overlay planes and a writeback connector, where this kernel's
# vkms has them, so more of the loop runs. Loaded already, it stays as it is.
[ -d /sys/module/vkms ] || modprobe vkms enable_cursor=1 enable_overlay=1 enable_writeback=1 || modprobe vkms
card=
for c in /sys/class/drm/card[0-9]; do
	case "$(readlink -f "$c/device")" in */vkms) card="/dev/dri/$(basename "$c")" ;; esac
done
[ -n "$card" ] || { echo "kms-smoke: no vkms display in /sys/class/drm"; exit 1; }

rm -rf "$OUT"
mkdir -p "$OUT/data"
sock="$OUT/bus.sock"
log="$OUT/session.log"
cat >"$OUT/session.conf" <<CONF
bus         always  bus=broker  $BIN/busd --socket $sock
perm        always  bus=system  $BIN/permd
db          always  bus=system  $BIN/dbd
compositor  always  bus=system  $BIN/compositor --backend kms --card $card --inject --windows 0
CONF
osctl() { "$BIN/osctl" --socket "$sock" "$@"; }
# Wait until a line matching $1 is in the log, at most $2 seconds.
seen() {
	i=0
	until grep -q "$1" "$log"; do
		i=$((i + 1))
		[ "$i" -le $(($2 * 10)) ] || { echo "kms-smoke: never logged: $1"; return 1; }
		sleep 0.1
	done
}

IDEALOS_NO_SANDBOX=1 IDEALOS_APP_HOST="$BIN/app-host" XDG_DATA_HOME="$OUT/data" XDG_RUNTIME_DIR="$OUT" \
	RUST_LOG=info "$BIN/session" "$OUT/session.conf" >/dev/null 2>"$log" &
session=$!
stop() {
	kill -TERM "$session" 2>/dev/null || true
	wait "$session" 2>/dev/null || true
}
trap stop EXIT

seen 'kms: first frame on screen' 60
until osctl app list >/dev/null 2>&1; do sleep 0.2; done
osctl app install "$SRC/fixtures/apps/counter/dist" >"$OUT/install.txt" 2>&1 || { cat "$OUT/install.txt"; exit 1; }
until osctl inspect windows 2>/dev/null | grep -q Counter; do sleep 0.2; done
# What the script checks, said as it goes; the first failure ends it.
ok() { echo "ok: $1"; }
fail() {
	echo "FAILED: $1"
	echo "--- the end of $log"
	tail -25 "$log"
	exit 1
}
count() { osctl inspect tree --app org.moxon-os.counter | grep -o 'Count: [0-9]*'; }
# Wait for the counter to say $1, at most 5 seconds.
counted() {
	i=0
	until [ "$(count)" = "Count: $1" ]; do
		i=$((i + 1))
		[ "$i" -le 50 ] || return 1
		sleep 0.1
	done
}
ok "the first frame is on the pretend display ($card), and an app's window opened"

# Where the app's button and its window's title bar are.
button=$(osctl inspect tree --app org.moxon-os.counter | sed -n 's/.*button #[0-9]* "Add one"  \([0-9]*\),\([0-9]*\) \([0-9]*\)×\([0-9]*\).*/\1 \2 \3 \4/p')
[ -n "$button" ] || fail "no Add one button in the app's window"
# shellcheck disable=SC2086 # four numbers
set -- $button
bx=$(($1 + $3 / 2))
by=$(($2 + $4 / 2))
window=$(osctl inspect windows | sed -n 's/.*"Counter" ([^)]*) \([0-9]*\),\([0-9]*\) .*/\1 \2/p')
# shellcheck disable=SC2086
set -- $window
tx=$(($1 + 120))
ty=$(($2 + 14))

# A mouse, through the kernel and libinput as a real one's events go: a click.
"$BIN/input-bench" "${W}x$H" "drag:$bx,$by,$bx,$by,60" wait:300
counted 1 || fail "a mouse click on the button didn't count: $(count)"
ok "a mouse click reached the app, and its answer was drawn"

# The window dragged by its title bar and back, which the compositor times itself.
"$BIN/input-bench" "${W}x$H" "drag:$tx,$ty,$((tx + 300)),$((ty + 200)),600" wait:500
seen 'drag (move)' 5 || fail "a drag of the window wasn't measured"
[ "$(osctl inspect windows | sed -n 's/.*"Counter" ([^)]*) \([0-9]*\),\([0-9]*\) .*/\1 \2/p')" = "$window" ] ||
	fail "the window didn't come back to $window"
ok "a window drag: $(grep -o 'drag (move).*' "$log" | tail -1 | cut -c1-110)"

# A tool's click, which arrives as a call on the bus.
osctl inspect click --text "Add one" --app org.moxon-os.counter >/dev/null
counted 2 || fail "a tool's click on the button didn't count: $(count)"
ok "a call from the bus was handled"

osctl screenshot "$OUT/screen.png" >/dev/null || fail "no screenshot"
[ "$(od -An -tx1 -N4 "$OUT/screen.png" | tr -d ' ')" = 89504e47 ] || fail "the screenshot isn't a PNG"
ok "a screenshot of the display ($(wc -c <"$OUT/screen.png") bytes)"

# The once-a-second readout runs at least once more, then a clean stop.
sleep 1.5
trap - EXIT
stop
grep -q 'kms: stopping on SIGTERM' "$log" || fail "the compositor didn't stop on SIGTERM"
[ "$(grep -c 'session: started compositor' "$log")" = 1 ] || fail "the compositor was started more than once"
# Other services may complain as the bus goes: only the compositor's errors count.
if grep -n 'panicked\|ERROR  *compositor' "$log"; then fail "errors in the log"; fi
ok "it stopped on SIGTERM, having started once, with no errors logged"
echo "slow frames (a software renderer): $(grep -c 'slow frame' "$log" || true)"
: >"$OUT/passed"
