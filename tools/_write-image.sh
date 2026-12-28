#!/bin/sh
# Sourced by tools/flash-sd and tools/flash-usb: write an image to a raw disk, showing
# how far it is.
#
#   write_image IMG RDISK     fails if dd does
#
# The count is dd's own, of what it has written to the disk: a counter in a pipe in
# front of dd would run ahead of a slow drive.

# dd's progress (macOS: a line a second, each ended by a carriage return) on stdin, as
# one line that updates: percent, amount, speed and time left. TOTAL is in bytes.
# Whatever else dd says, such as an error, goes on lines of its own below it.
show_progress() { # TOTAL
	awk -v total="$1" 'BEGIN { RS = "\r" }
	/^ *[0-9]+ bytes .*transferred [0-9.]+s/ {
		seconds = $0
		sub(/.*transferred /, "", seconds)
		speed = seconds + 0 > 0 ? $1 / (seconds + 0) : 0
		left = speed > 0 ? int((total - $1) / speed + 0.5) : 0
		printf "\r%3d%%  %.2f of %.2f GB  %.1f MB/s  %d:%02d left\033[K", \
			int($1 * 100 / total), $1 / 1e9, total / 1e9, speed / 1e6, int(left / 60), left % 60
		fflush()
		next
	}
	{
		n = split($0, lines, "\n")
		for (i = 1; i <= n; i++) {
			if (lines[i] ~ /records (in|out)$/ || lines[i] == "") continue
			if (split(lines[i], word, " ") && lines[i] ~ /^[0-9]+ bytes transferred in /) {
				printf "\r%3d%%  %.2f of %.2f GB written\033[K\n", \
					int(word[1] * 100 / total), word[1] / 1e9, total / 1e9
			} else {
				printf "\r%s\033[K\n", lines[i]
			}
		}
	}'
}

write_image() { # IMG RDISK
	# SUDO is empty in tests, which write to files.
	_sudo="${SUDO-sudo}"
	if [ ! -t 1 ]; then
		$_sudo dd if="$1" of="$2" bs=4m
		return
	fi
	# Ask for the password before dd's messages go through the pipe.
	[ -z "$_sudo" ] || $_sudo -v || return
	_total=$(wc -c <"$1")
	# dd's exit status comes back on descriptor 3, since a pipe returns only its last
	# command's; the progress goes around it on 4. No status (Ctrl-C) is a failure.
	{
		_status=$({
			{
				if $_sudo dd if="$1" of="$2" bs=4m status=progress 2>&1; then
					echo 0 >&3
				else
					echo $? >&3
				fi
			} | show_progress "$((_total))" >&4
		} 3>&1)
	} 4>&1
	return "${_status:-1}"
}
