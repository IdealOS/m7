# Shared by scripts that log in to a running dev image as root. Source, do not run.
# Set REPO, HOST and PORT first. KEY and KNOWN_HOSTS may override the login key and
# where host keys are kept.
#
# Both are in image/output, which tools/build-image writes in the checkout that
# built the image. A git worktree has none of its own, so it uses its main
# checkout's: the same key every image built there accepts.
# shellcheck shell=sh
DEVICE_OUT="$REPO/image/output"
if [ ! -f "$DEVICE_OUT/dev-key" ]; then
	common="$(git -C "$REPO" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
	if [ -n "$common" ] && [ -f "$(dirname "$common")/image/output/dev-key" ]; then
		DEVICE_OUT="$(dirname "$common")/image/output"
	fi
fi
KEY="${KEY:-$DEVICE_OUT/dev-key}"
KNOWN_HOSTS="${KNOWN_HOSTS:-$DEVICE_OUT/known_hosts}"

if [ -n "${DEVICE_REMOTE:-}" ]; then
	# Tests: a command that stands in for ssh and runs the remote command itself.
	remote() { "$DEVICE_REMOTE" "$@"; }
else
	[ -f "$KEY" ] || { echo "No $KEY. tools/build-image makes it; rebuild and reflash the image."; exit 1; }

	remote() {
		ssh -i "$KEY" -p "$PORT" -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=10 \
			-o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$KNOWN_HOSTS" \
			"root@$HOST" "$@"
	}
fi

# --- The device's lease ------------------------------------------------------
# Several sessions share one Pi. Before anything that disturbs it (restarting session,
# rebooting, flashing, changing the display, timing a benchmark) a session takes an
# exclusive lease with tools/pi-claim; read-only looks take a shared one. The lease is
# kept on the device by tools/pi-lease.sh, so every checkout sees the same one.

# Who this checkout is to the lease: PI_LEASE_OWNER, else its branch, else its
# directory's name.
lease_owner() {
	o="${PI_LEASE_OWNER:-$(git -C "$REPO" branch --show-current 2>/dev/null || true)}"
	[ -n "$o" ] || o="$(basename "$REPO")"
	printf %s "$o" | tr -c 'A-Za-z0-9._/-' _
}

# This checkout's own directory on the device (AGENTS.md: "Using the Pi"): /data/
# and the lease owner with each / made a -, so branch claude/foo keeps its files in
# /data/claude-foo, one level down, not in a /data/claude/ shared by every branch.
owner_dir() { printf '/data/%s' "$(lease_owner | tr '/' '-')"; }

# One argument, quoted for the remote shell.
sh_quote() { printf "'%s'" "$(printf %s "$1" | sed "s/'/'\\\\''/g")"; }

# lease ACTION ARGS...: run tools/pi-lease.sh on the device (see it for the actions).
lease() {
	args=""
	for a in "$@"; do args="$args $(sh_quote "$a")"; done
	remote "set --$args
$(cat "$REPO/tools/pi-lease.sh")"
}

# require_lease exclusive|shared: stop unless this checkout holds such a lease on
# HOST. A QEMU guest on this Mac (localhost) is each session's own, so needs none.
require_lease() {
	case "$HOST" in localhost | 127.0.0.1 | ::1) return 0 ;; esac
	_owner="$(lease_owner)"
	_status=0
	_out="$(lease check "$_owner" "$1")" || _status=$?
	[ "$_status" -eq 0 ] && return 0
	if [ "$_status" -ne 3 ]; then
		printf '%s\n' "$_out"
		echo "$(basename "$0"): couldn't check the lease on $HOST (status $_status)."
		exit 1
	fi
	_a=an _flag=""
	[ "$1" = shared ] && _a=a _flag=" --shared"
	echo "$(basename "$0"): this uses $HOST, so it needs $_a $1 lease, and $_owner holds none."
	printf '%s\n' "$_out"
	echo "Claim one first:  tools/pi-claim $HOST \"what you're doing\"$_flag"
	echo "(If the lease you hold has another name, set PI_LEASE_OWNER to it.)"
	exit 3
}

# The CPU frequency policy, for benchmark reports: numbers depend on it.
cpu_policy() {
	# shellcheck disable=SC2016 # expanded on the device
	remote 'f=/sys/devices/system/cpu/cpu0/cpufreq
		if [ -r $f/scaling_governor ]; then
			echo "cpu policy: $(cat $f/scaling_governor) governor, max $(($(cat $f/scaling_max_freq) / 1000)) MHz"
		else
			echo "cpu policy: no cpufreq"
		fi'
}

# way_back OSCTL: take a restore point before the system changes, or stop. Without one
# (they can be off), a finished backup from the last day will do. OSCTL is the remote
# shell that sets $o to the device's osctl.
way_back() {
	# shellcheck disable=SC2016 # expanded on the device
	remote "$1"' if $o db take-restore-point >/dev/null 2>&1; then echo "Took a restore point."; exit 0; fi
		taken=$( { $o backup offsite status; $o backup status; } 2>/dev/null | tr -d " \t\n" |
			grep -o "\"last\":{[^}]*\"taken\":[0-9]*" | sed "s/.*://" | sort -n | tail -1)
		hours=$((($(date +%s) - ${taken:-0} / 1000) / 3600))
		if [ "$hours" -lt 24 ]; then echo "No restore point, but the last backup is $hours hours old."; exit 0; fi
		echo "No restore point could be taken, and there is no backup from the last day."; exit 1' </dev/null && return 0
	echo "Nothing is switched: $HOST still starts the system it runs now. Back it up (Settings, Backup), then run this again."
	return 1
}
