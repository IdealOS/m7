# Shared by scripts that put files in this Mac's own Moxon folder. Source, do not run.
# shellcheck shell=sh

# The folder in ~/.local/share: idealos, or moxon where that's the one there is (as
# crates/bus-client/src/paths.rs chooses).
data_dir() {
	share="${XDG_DATA_HOME:-$HOME/.local/share}"
	if [ ! -d "$share/idealos" ] && [ -d "$share/moxon" ]; then
		echo "$share/moxon"
	else
		echo "$share/idealos"
	fi
}
