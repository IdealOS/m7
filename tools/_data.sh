# Shared by scripts that put files in this Mac's own Moxon folder. Source, do not run.
# shellcheck shell=sh

# The folder in ~/.local/share: moxon, or idealos where that's there from before the
# rename (as crates/bus-client/src/paths.rs chooses).
data_dir() {
	share="${XDG_DATA_HOME:-$HOME/.local/share}"
	if [ -d "$share/idealos" ]; then
		echo "$share/idealos"
	else
		echo "$share/moxon"
	fi
}
