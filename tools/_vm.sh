# Shared helpers for scripts that drive the idealos-build VM. Source, do not run.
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

# Copy the repo to ~/idealos inside the VM (a path without spaces).
vm_sync() {
	rsync -a --delete -e "ssh -F $SSH_CONFIG" \
		--exclude target --exclude node_modules --exclude image/output --exclude .git \
		"$REPO/" "lima-$VM:idealos/"
}

# Cargo checks in the VM (tools/lint-device) run from a copy of this checkout of its
# own, ~/src/<checkout folder name>, so agents working in several worktrees at once
# don't overwrite each other's source. They all share one target directory,
# ~/lint-target: the dependencies are built once, and cargo's lock on it makes
# concurrent runs wait their turn. (Buildroot builds use ~/idealos, which its
# configuration names, through vm_sync.)
VM_SRC="src/$(basename "$REPO")"
VM_TARGET='$HOME/lint-target'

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
