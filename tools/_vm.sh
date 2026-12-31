# Shared helpers for scripts that drive the idealos-build VM. Source, do not run.
# On Linux there is no VM: the same commands run on this machine, with a folder of
# their own ($BUILD_HOME) standing in for the VM's home (tools/setup-build-linux
# installs what they need). So far the image scripts work that way (build-image,
# build-toolchain, build-browser-host, build-device-bins); the rest still need Lima.
# shellcheck shell=sh
VM=idealos-build
REPO="$(cd "$(dirname "$0")/.." && pwd)"
SSH_CONFIG="$HOME/.lima/$VM/ssh.config"
LOCAL=
[ "$(uname -s)" = Linux ] && LOCAL=1
BUILD_HOME="${IDEALOS_BUILD_HOME:-$HOME/idealos-build}"
# 2026.08 or newer: the 2026.02 LTS branch ships Rust 1.88, older than the workspace needs.
BUILDROOT_VERSION="${BUILDROOT_VERSION:-2026.08.2}"

vm_require() {
	if [ -n "$LOCAL" ]; then
		for tool in make gcc rsync wget cpio bc; do
			command -v "$tool" >/dev/null || { echo "No $tool. Run: tools/setup-build-linux"; exit 1; }
		done
		mkdir -p "$BUILD_HOME"
		return
	fi
	command -v limactl >/dev/null || { echo "Lima is not installed. Run: brew install lima"; exit 1; }
	limactl list -q 2>/dev/null | grep -qx "$VM" || { echo "No build VM. Run: tools/setup-build-vm"; exit 1; }
	limactl start "$VM" >/dev/null 2>&1 || true
}

# The copy of the repo Buildroot builds from in the VM. Every checkout shares
# ~/idealos, so a sync from another one during a build mixes the two; set
# VM_IMAGE_SRC to a folder of its own for a long build (one path, no spaces). An
# output tree remembers the folder it was configured from.
VM_IMAGE_SRC="${VM_IMAGE_SRC:-idealos}"

# Stop unless $REPO is a checkout of this repo. It's worked out from $0, the script that
# sourced this. Sourced any other way (sh -c '. tools/_vm.sh') it can be the folder all
# the checkouts are in, and syncing that once copied 13 GB, private keys included, and
# all but filled the VM's disk.
vm_check_repo() {
	[ -e "$REPO/.git" ] && [ -f "$REPO/image/external.desc" ] && [ -f "$REPO/tools/_vm.sh" ] && return
	echo "$REPO isn't a checkout of this repo, so it isn't copied to the build VM." >&2
	echo "Source tools/_vm.sh only from a script in tools/." >&2
	exit 1
}

# Copy the repo to ~/$VM_IMAGE_SRC inside the VM.
vm_sync() {
	vm_check_repo
	# The source synced has no .git, so say which branch and commit it is for the
	# build stamp each binary carries (crates/protocol/build.rs reads these; the
	# Buildroot package passes them to cargo).
	printf 'IDEALOS_BUILD_BRANCH=%s IDEALOS_BUILD_COMMIT=%s IDEALOS_BUILD_TIME=%s\n' \
		"$(git -C "$REPO" rev-parse --abbrev-ref HEAD 2>/dev/null)" \
		"$(git -C "$REPO" rev-parse --short=10 HEAD 2>/dev/null)" \
		"$(git -C "$REPO" log -1 --format=%ct 2>/dev/null)" >"$REPO/build-stamp.env"
	vm_rsync --delete \
		--exclude target --exclude node_modules --exclude image/output --exclude .git \
		"$REPO/" "$(vm_path "$VM_IMAGE_SRC")/"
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
	vm_check_repo
	vm_run "mkdir -p ~/src"
	rsync -a --delete -e "ssh -F $SSH_CONFIG" \
		--exclude target --exclude node_modules --exclude image/output --exclude .git \
		"$REPO/" "lima-$VM:$VM_SRC/"
}

# vm_run COMMANDS: run them in the VM (or here, on Linux). ~ and $HOME in them are the
# VM's home (or $BUILD_HOME).
vm_run() {
	if [ -z "$LOCAL" ]; then
		limactl shell "$VM" bash -lc "$1"
		return
	fi
	# rustup and cargo stay where they are. Buildroot refuses a PATH with spaces or
	# empty entries in it (WSL2 adds Windows' folders).
	(
		cd "$BUILD_HOME"
		CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
		RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
		PATH=$(printf '%s:%s' "$CARGO_HOME/bin" "$PATH" | tr ':' '\n' | grep -v '[[:space:]]' | grep . | paste -sd: -)
		export CARGO_HOME RUSTUP_HOME PATH
		HOME="$BUILD_HOME" bash -c "$1"
	)
}

# vm_path PATH: how vm_rsync names PATH in the VM's home.
vm_path() {
	if [ -n "$LOCAL" ]; then echo "$BUILD_HOME/$1"; else echo "lima-$VM:$1"; fi
}

# rsync to or from the VM: vm_rsync [OPTIONS] SOURCE DEST, one of them a vm_path.
vm_rsync() {
	if [ -n "$LOCAL" ]; then rsync -a "$@"; else rsync -a -e "ssh -F $SSH_CONFIG" "$@"; fi
}

vm_fetch() { # vm_fetch REMOTE_DIR LOCAL_DIR
	mkdir -p "$2"
	vm_rsync "$(vm_path "$1")/" "$2/"
}
