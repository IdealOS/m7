# Shared by scripts that log in to a running dev image as root. Source, do not run.
# Set REPO, HOST and PORT first. KEY and KNOWN_HOSTS may override the login key and
# where host keys are kept.
#
# Both are in image/output, which tools/build-image writes in the checkout that
# built the image. A git worktree has none of its own, so it uses its main
# checkout's: the same key every image built there accepts.
DEVICE_OUT="$REPO/image/output"
if [ ! -f "$DEVICE_OUT/dev-key" ]; then
	common="$(git -C "$REPO" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
	if [ -n "$common" ] && [ -f "$(dirname "$common")/image/output/dev-key" ]; then
		DEVICE_OUT="$(dirname "$common")/image/output"
	fi
fi
KEY="${KEY:-$DEVICE_OUT/dev-key}"
KNOWN_HOSTS="${KNOWN_HOSTS:-$DEVICE_OUT/known_hosts}"

[ -f "$KEY" ] || { echo "No $KEY. tools/build-image makes it; rebuild and reflash the image."; exit 1; }

remote() {
	ssh -i "$KEY" -p "$PORT" -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=10 \
		-o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$KNOWN_HOSTS" \
		"root@$HOST" "$@"
}
