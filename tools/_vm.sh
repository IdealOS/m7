# Shared helpers for scripts that drive the idealos-build VM. Source, do not run.
# shellcheck shell=sh
VM=idealos-build
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SSH_CONFIG="$HOME/.lima/$VM/ssh.config"
# 2026.08 or newer: the 2026.02 LTS branch ships Rust 1.88, older than the workspace needs.
BUILDROOT_VERSION="${BUILDROOT_VERSION:-2026.08.2}"

vm_require() {
	command -v limactl >/dev/null || { echo "Lima is not installed. Run: brew install lima"; exit 1; }
	limactl list -q 2>/dev/null | grep -qx "$VM" || { echo "No build VM. Run: tools/setup-build-vm"; exit 1; }
	limactl start "$VM" >/dev/null 2>&1 || true
}

# The copy of the repo Buildroot builds from in the VM. Every checkout shares
# ~/idealos, so a sync from another one during a build mixes the two; set
# VM_IMAGE_SRC to a folder of its own for a long build (one path, no spaces). An
# output tree remembers the folder it was configured from.
VM_IMAGE_SRC="${VM_IMAGE_SRC:-idealos}"

# Copy the repo to ~/$VM_IMAGE_SRC inside the VM.
vm_sync() {
	# The source synced has no .git, so say which branch and commit it is for the
	# build stamp each binary carries (crates/protocol/build.rs reads these; the
	# Buildroot package passes them to cargo).
	printf 'IDEALOS_BUILD_BRANCH=%s IDEALOS_BUILD_COMMIT=%s IDEALOS_BUILD_TIME=%s\n' \
		"$(git -C "$REPO" rev-parse --abbrev-ref HEAD 2>/dev/null)" \
		"$(git -C "$REPO" rev-parse --short=10 HEAD 2>/dev/null)" \
		"$(git -C "$REPO" log -1 --format=%ct 2>/dev/null)" >"$REPO/build-stamp.env"
	rsync -a --delete -e "ssh -F $SSH_CONFIG" \
		--exclude target --exclude node_modules --exclude image/output --exclude .git \
		"$REPO/" "lima-$VM:$VM_IMAGE_SRC/"
}

# Cargo checks in the VM (tools/lint-device) run from a copy of this checkout of its
# own, ~/src/<checkout folder name>, so agents working in several worktrees at once
# don't overwrite each other's source. They all share one target directory,
# ~/lint-target, so the dependencies are built once (see vm_cargo_shared). (Buildroot
# builds use ~/idealos, which its configuration names, through vm_sync.)
VM_SRC="src/$(basename "$REPO")"
# shellcheck disable=SC2034,SC2016 # used by the scripts that source this; expanded in the VM
VM_TARGET='$HOME/lint-target'

# vm_cargo_shared TARGET_DIR PROFILE COMMANDS: run shell COMMANDS in ~/$VM_SRC with
# CARGO_TARGET_DIR=TARGET_DIR, a target directory every checkout shares.
#
# Cargo decides a workspace crate is up to date by the sources its last build read.
# Built last from another checkout's copy, whose files haven't changed since, it
# counts as fresh however this checkout's differ, and what comes out is the other
# checkout's build: tools/deploy-one once handed back another worktree's compositor,
# and a clippy run can pass on code it never saw. So the directory remembers which
# checkout last built in it, and when that changes, the checkout's own crates (every
# package from a path, glyphon in third_party too, which isn't a workspace member)
# are cleaned first, in PROFILE ("--release", or "" for dev); registry and git
# dependencies stay built.
# A lock keeps checkouts from building in it at once, from the cleaning to whatever
# COMMANDS copy out of it.
vm_cargo_shared() {
	vm_run "set -e
	cd ~/$VM_SRC
	export CARGO_TARGET_DIR=$1
	mkdir -p \"\$CARGO_TARGET_DIR\"
	exec 9>\"\$CARGO_TARGET_DIR/.checkout.lock\"
	flock 9
	if [ \"\$(cat \"\$CARGO_TARGET_DIR/.checkout\" 2>/dev/null)\" != '$VM_SRC' ]; then
		echo 'Last built here from another checkout: rebuilding the crates from paths.'
		cargo metadata --format-version 1 --locked | jq -r '.packages[] | select(.source == null) | .name' |
			sed 's/^/-p /' | xargs cargo clean -q $2
		echo '$VM_SRC' >\"\$CARGO_TARGET_DIR/.checkout\"
	fi
	$3"
}

# Copy the repo to ~/$VM_SRC inside the VM.
vm_sync_src() {
	vm_run "mkdir -p ~/src"
	rsync -a --delete -e "ssh -F $SSH_CONFIG" \
		--exclude target --exclude node_modules --exclude image/output --exclude .git \
		"$REPO/" "lima-$VM:$VM_SRC/"
}

vm_run() {
	limactl shell "$VM" bash -lc "$1"
}

vm_fetch() { # vm_fetch REMOTE_DIR LOCAL_DIR
	mkdir -p "$2"
	rsync -a -e "ssh -F $SSH_CONFIG" "lima-$VM:$1/" "$2/"
}
