# The lease on a shared dev device: who may disturb it, for what, and until when.
# This runs ON the device (busybox ash): tools/_device.sh's lease() sends it as the
# ssh command, after `set --` with the arguments. Not run on the Mac.
#
#   claim OWNER exclusive|shared MINUTES PURPOSE   take or renew OWNER's lease
#   release OWNER                                   drop OWNER's lease
#   check OWNER exclusive|shared                    does OWNER hold a lease that good?
#   who [OWNER]                                     list the live leases (OWNER's marked)
#
# The lease file has one line per holder: OWNER TAB KIND TAB EXPIRES TAB PURPOSE, with
# EXPIRES in seconds since 1970 on the device's clock. A line past its expiry counts
# as gone, so a session that crashed holds nothing for long. An exclusive lease
# excludes every other; shared ones overlap each other. Changes happen under flock on
# the lock file and replace the lease file by rename, so two sessions claiming at
# once can't both win, and nobody reads a half-written file.
#
# It lives on /data, not /run: /run is tmpfs, and a lease taken to reboot the device
# must still be there when it comes back.
#
# Exit status: 0 done (or held), 3 busy (or not held), 2 bad arguments.
# shellcheck shell=sh
set -eu
DIR="${LEASE_DIR:-/data/pi-lease}"
FILE="$DIR/lease"
NOW="${LEASE_NOW:-$(date +%s)}"
TAB="$(printf '\t')"

usage() { echo "pi-lease: $1" >&2; exit 2; }
case "${1:-}" in claim | release | check | who) ;; *) usage "unknown action ${1:-(none)}" ;; esac
action="$1"
shift
owner="${1:-}"
case "$owner" in
	"") [ "$action" = who ] || usage "no owner" ;;
	*[!A-Za-z0-9._/-]*) usage "an owner is letters, digits and . _ / -" ;;
esac
case "$action" in
	claim | check)
		case "${2:-}" in exclusive | shared) ;; *) usage "a lease is exclusive or shared" ;; esac
		;;
esac

# The live lines, minus OWNER's when given.
live() {
	[ -f "$FILE" ] || return 0
	awk -F "$TAB" -v now="$NOW" -v skip="${1:-}" '$3 > now && $1 != skip' "$FILE"
}
# Lines as people read them, OWNER's marked.
show() {
	awk -F "$TAB" -v now="$NOW" -v me="${1:-}" '{
		printf "  %s: %s, %d min left: %s%s\n", $1, $2, int(($3 - now + 59) / 60), $4, ($1 == me ? "  (you)" : "")
	}'
}
# Run the rest under the lock. Readers take it too, so they never see a lease
# between a claim's check and its write.
locked() {
	mkdir -p "$DIR"
	exec 9>>"$DIR/lock"
	flock 9
}

case "$action" in
claim)
	kind="$2"
	minutes="${3:-}"
	case "$minutes" in "" | *[!0-9]*) usage "minutes is a whole number" ;; esac
	[ "$minutes" -ge 1 ] || usage "minutes is at least 1"
	purpose="$(printf %s "${4:-}" | tr '\t\n' '  ')"
	locked
	others="$(live "$owner")"
	if [ "$kind" = exclusive ]; then
		blocking="$others"
	else
		blocking="$(printf '%s\n' "$others" | awk -F "$TAB" '$2 == "exclusive"')"
	fi
	if [ -n "$blocking" ]; then
		echo "busy: held by"
		printf '%s\n' "$blocking" | show
		exit 3
	fi
	{
		[ -z "$others" ] || printf '%s\n' "$others"
		printf '%s\t%s\t%s\t%s\n' "$owner" "$kind" "$((NOW + minutes * 60))" "$purpose"
	} >"$FILE.new"
	mv "$FILE.new" "$FILE"
	live | show "$owner"
	;;
release)
	locked
	mine="$(live | awk -F "$TAB" -v o="$owner" '$1 == o')"
	others="$(live "$owner")"
	if [ -z "$others" ]; then
		rm -f "$FILE"
	else
		printf '%s\n' "$others" >"$FILE.new"
		mv "$FILE.new" "$FILE"
	fi
	if [ -n "$mine" ]; then echo "released"; else echo "held none"; fi
	;;
check)
	locked
	held="$(live | awk -F "$TAB" -v o="$owner" -v k="$2" '$1 == o && (k == "shared" || $2 == "exclusive")')"
	[ -n "$held" ] && exit 0
	current="$(live)"
	if [ -n "$current" ]; then
		echo "held by"
		printf '%s\n' "$current" | show "$owner"
	else
		echo "free: nobody holds a lease"
	fi
	exit 3
	;;
who)
	locked
	current="$(live)"
	if [ -n "$current" ]; then
		printf '%s\n' "$current" | show "$owner"
	else
		echo "  free: nobody holds a lease"
	fi
	;;
esac
