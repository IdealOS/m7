#!/bin/sh
# Runs after packages are installed, before the root filesystem image is made.
set -e
TARGET_DIR="$1"
BOARD_COMMON="$(dirname "$0")"
mkdir -p "$TARGET_DIR/data"
# The system's folders had other names before the rename to Moxon (#1597). A target
# folder kept from a build before that has what's installed now in the old one, through
# a link, or an old one left beside the new.
for dir in usr/libexec etc usr/share opt; do
	if [ -L "$TARGET_DIR/$dir/moxon" ]; then
		rm "$TARGET_DIR/$dir/moxon"
		[ ! -d "$TARGET_DIR/$dir/idealos" ] || mv "$TARGET_DIR/$dir/idealos" "$TARGET_DIR/$dir/moxon"
	fi
	rm -rf "$TARGET_DIR/$dir/idealos"
done
rm -f "$TARGET_DIR/usr/lib/libidealos-llm.so"
# RELEASE=VERSION tools/build-image leaves the version here (not in git) for an image
# people download; without it this is a dev image. The marker turns on what only a dev
# image has: the writable overlay on /opt/moxon and /data/session.conf (S05data,
# start-session).
RELEASE=
[ -f "$BOARD_COMMON/release" ] && RELEASE=$(cat "$BOARD_COMMON/release")
if [ -n "$RELEASE" ]; then
	rm -rf "$TARGET_DIR/etc/moxon/dev-image" "$TARGET_DIR/opt/moxon"
	# Buildroot writes its own os-release before this script, on every build.
	cat >"$TARGET_DIR/usr/lib/os-release" <<EOF
NAME="Moxon"
ID=moxon
ID_LIKE=buildroot
VERSION="$RELEASE"
VERSION_ID=$RELEASE
PRETTY_NAME="Moxon $RELEASE"
HOME_URL="https://moxon-os.org"
BUG_REPORT_URL="https://github.com/moxonhq/moxon-os/issues"
EOF
	ln -snf ../usr/lib/os-release "$TARGET_DIR/etc/os-release"
else
	mkdir -p "$TARGET_DIR/opt/moxon/bin"
	touch "$TARGET_DIR/etc/moxon/dev-image"
fi
# When the image was built: the earliest the clock can be (see usr/libexec/moxon/clock).
date -u +%s >"$TARGET_DIR/etc/moxon/built"

# Links from the folders' old names: a /data/session.conf or a script on /data from
# before the rename still finds its programs. They go two updates after it (#1597).
for dir in usr/libexec etc usr/share opt; do
	[ ! -d "$TARGET_DIR/$dir/moxon" ] || ln -s moxon "$TARGET_DIR/$dir/idealos"
done

# The root filesystem is read-only, so Buildroot points /etc/dropbear at /var/run
# and dropbear makes new host keys on every boot. Keep them on /data instead (S05data
# creates the directory) so the host key, and ssh's known_hosts entry, stay valid.
ln -snf /data/etc/dropbear "$TARGET_DIR/etc/dropbear"

# NetworkManager keeps saved networks (with their passwords) and its state on
# /data too (S05data creates the directories).
if [ -d "$TARGET_DIR/etc/NetworkManager" ]; then
	rm -rf "$TARGET_DIR/etc/NetworkManager/system-connections" "$TARGET_DIR/var/lib/NetworkManager"
	mkdir -p "$TARGET_DIR/var/lib"
	ln -snf /data/etc/NetworkManager/system-connections "$TARGET_DIR/etc/NetworkManager/system-connections"
	ln -snf /data/var/lib/NetworkManager "$TARGET_DIR/var/lib/NetworkManager"
fi

# bluetoothd keeps paired devices (with their link keys) on /data, so pairings
# survive a reboot (S05data creates the directory). Only boards with Bluetooth.
if [ -x "$TARGET_DIR/usr/libexec/bluetooth/bluetoothd" ]; then
	rm -rf "$TARGET_DIR/var/lib/bluetooth"
	mkdir -p "$TARGET_DIR/var/lib"
	ln -snf /data/var/lib/bluetooth "$TARGET_DIR/var/lib/bluetooth"
fi

# bluealsa keeps what it knows of each headset (its volume, its codec) the same
# way. Without the directory it logs "Couldn't save storage" as each one goes.
if [ -x "$TARGET_DIR/usr/bin/bluealsa" ]; then
	rm -rf "$TARGET_DIR/var/lib/bluealsa"
	mkdir -p "$TARGET_DIR/var/lib"
	ln -snf /data/var/lib/bluealsa "$TARGET_DIR/var/lib/bluealsa"
fi

# audiod writes a sound output for each connected Bluetooth headset to
# /run/audiod/alsa (crates/audiod/src/bluetooth.rs). ALSA loads every file in
# /var/lib/alsa/conf.d, and carries on when the directory isn't there, so point
# it at audiod's.
mkdir -p "$TARGET_DIR/var/lib/alsa"
rm -rf "$TARGET_DIR/var/lib/alsa/conf.d"
ln -snf /run/audiod/alsa "$TARGET_DIR/var/lib/alsa/conf.d"

# Name lookup: NetworkManager writes the resolver config it got from DHCP to
# /run/NetworkManager/resolv.conf (the root filesystem is read-only), so point
# /etc/resolv.conf there. Buildroot's skeleton points it at /run/resolv.conf,
# which nothing writes.
ln -snf ../run/NetworkManager/resolv.conf "$TARGET_DIR/etc/resolv.conf"

# browser-host (the web service: Servo) builds natively in the VM, not as a
# Buildroot package; tools/build-browser-host leaves it here. The x86_64 one is
# cross-built, and kept apart: the VM's own is aarch64.
BROWSER_HOST="$HOME/browser-host/browser-host"
grep -q '^BR2_x86_64=y' "$BR2_CONFIG" && BROWSER_HOST="$HOME/browser-host-x86_64/browser-host"
if [ -x "$BROWSER_HOST" ]; then
	install -D -m 0755 "$BROWSER_HOST" "$TARGET_DIR/usr/bin/browser-host"
elif [ -n "$RELEASE" ]; then
	echo "post-build: no $BROWSER_HOST (run tools/build-browser-host): a release needs its web service" >&2
	exit 1
else
	echo "post-build: no $BROWSER_HOST (run tools/build-browser-host); the image has no web service" >&2
	rm -f "$TARGET_DIR/usr/bin/browser-host"
fi

# tools/build-image puts the public half of image/output/dev-key here, so
# tools/deploy-to-pi can log in as root. It is not in git. A dev image without it
# can't be reached once it boots: refuse to make one. (It went missing when another
# checkout synced ~/idealos mid-build: #732.) A release has neither the key nor an SSH
# server; the program stays, since it's the ssh and scp commands too.
rm -rf "$TARGET_DIR/root/.ssh"
if [ -n "$RELEASE" ]; then
	rm -f "$TARGET_DIR/etc/init.d/S50dropbear"
elif [ ! -f "$BOARD_COMMON/dev-key.pub" ]; then
	echo "post-build: no $BOARD_COMMON/dev-key.pub (tools/build-image copies it in): the image would refuse SSH" >&2
	exit 1
else
	install -d -m 0700 "$TARGET_DIR/root/.ssh"
	install -m 0600 "$BOARD_COMMON/dev-key.pub" "$TARGET_DIR/root/.ssh/authorized_keys"
fi

# Demo images (DEMO=1 tools/build-image, which writes the demo library here with
# crates/demo-content; it is not in git): bake the library in, and start in demo
# mode: a pretend Gmail account (maild --fake) and Jellyfin server (jellyfind --fake), importd allowed the library's
# folder, and import-demo importing it on the first boot.
CONF="$TARGET_DIR/etc/moxon/session.conf"
if [ -d "$BOARD_COMMON/demo-content" ]; then
	rm -rf "$TARGET_DIR/usr/share/moxon/demo"
	mkdir -p "$TARGET_DIR/usr/share/moxon"
	cp -R "$BOARD_COMMON/demo-content" "$TARGET_DIR/usr/share/moxon/demo"
	sed -i \
		-e 's|dev-exec maild$|dev-exec maild --fake|' \
		-e 's|dev-exec jellyfind$|dev-exec jellyfind --fake|' \
		-e 's|dev-exec importd$|dev-exec importd --dir /usr/share/moxon/demo|' \
		"$CONF"
	grep -q '^demo ' "$CONF" || cat >>"$CONF" <<'EOF'
# Demo image: imports the demo library on the first boot (usr/libexec/moxon/import-demo).
demo           never                          /usr/libexec/moxon/import-demo
EOF
else
	rm -rf "$TARGET_DIR/usr/share/moxon/demo"
fi
