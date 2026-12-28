#!/bin/sh
# Runs after packages are installed, before the root filesystem image is made.
set -e
TARGET_DIR="$1"
BOARD_COMMON="$(dirname "$0")"
mkdir -p "$TARGET_DIR/data" "$TARGET_DIR/opt/idealos/bin"
# Phase 0 only builds dev images. A release defconfig will drop this marker.
touch "$TARGET_DIR/etc/idealos/dev-image"
# When the image was built: the earliest the clock can be (see usr/libexec/idealos/clock).
date -u +%s >"$TARGET_DIR/etc/idealos/built"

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
else
	echo "post-build: no $BROWSER_HOST (run tools/build-browser-host); the image has no web service" >&2
	rm -f "$TARGET_DIR/usr/bin/browser-host"
fi

# tools/build-image puts the public half of image/output/dev-key here, so
# tools/deploy-to-pi can log in as root. It is not in git. Every image is a dev
# image, so one without it can't be reached once it boots: refuse to make one.
# (It went missing when another checkout synced ~/idealos mid-build: #732.)
if [ ! -f "$BOARD_COMMON/dev-key.pub" ]; then
	echo "post-build: no $BOARD_COMMON/dev-key.pub (tools/build-image copies it in): the image would refuse SSH" >&2
	exit 1
fi
install -d -m 0700 "$TARGET_DIR/root/.ssh"
install -m 0600 "$BOARD_COMMON/dev-key.pub" "$TARGET_DIR/root/.ssh/authorized_keys"

# Demo images (DEMO=1 tools/build-image, which writes the demo library here with
# crates/demo-content; it is not in git): bake the library in, and start in demo
# mode: a pretend Gmail account (maild --fake) and Jellyfin server (jellyfind --fake), importd allowed the library's
# folder, and import-demo importing it on the first boot.
CONF="$TARGET_DIR/etc/idealos/session.conf"
if [ -d "$BOARD_COMMON/demo-content" ]; then
	rm -rf "$TARGET_DIR/usr/share/idealos/demo"
	mkdir -p "$TARGET_DIR/usr/share/idealos"
	cp -R "$BOARD_COMMON/demo-content" "$TARGET_DIR/usr/share/idealos/demo"
	sed -i \
		-e 's|dev-exec maild$|dev-exec maild --fake|' \
		-e 's|dev-exec jellyfind$|dev-exec jellyfind --fake|' \
		-e 's|dev-exec importd$|dev-exec importd --dir /usr/share/idealos/demo|' \
		"$CONF"
	grep -q '^demo ' "$CONF" || cat >>"$CONF" <<'EOF'
# Demo image: imports the demo library on the first boot (usr/libexec/idealos/import-demo).
demo           never                          /usr/libexec/idealos/import-demo
EOF
else
	rm -rf "$TARGET_DIR/usr/share/idealos/demo"
fi
