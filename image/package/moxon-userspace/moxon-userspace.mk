################################################################################
#
# moxon-userspace: build the Rust workspace at the root of this repository.
#
################################################################################

MOXON_USERSPACE_VERSION = 0.1.0
MOXON_USERSPACE_SITE = $(BR2_EXTERNAL_MOXON_PATH)/..
MOXON_USERSPACE_SITE_METHOD = local
MOXON_USERSPACE_LICENSE = Apache-2.0
MOXON_USERSPACE_LICENSE_FILES = LICENSE

# Services that talk to the system's D-Bus (NetworkManager, BlueZ, bluealsa) need
# a name in /etc/passwd: the bus drops a caller it can't look up, so the bare
# numbers the other services run as (user=N in session.conf, #1437) don't do.
# The numbers here are the ones session.conf gives them. moxon-audio is in group
# audio, which owns the sound devices and which bluealsa's policy lets call it.
# username uid group gid password home shell groups comment
define MOXON_USERSPACE_USERS
	moxon-net 2125 moxon-net 2125 * - - - Moxon network service
	moxon-bluetooth 2126 moxon-bluetooth 2126 * - - - Moxon Bluetooth service
	moxon-audio 2122 moxon-audio 2122 * - - audio Moxon audio service
endef

# The compositor's KMS backend links libinput (which finds devices through udev)
# and libxkbcommon; the udev crate finds libudev with pkg-config. audiod's sound
# output (cpal) links alsa-lib, also found with pkg-config.
MOXON_USERSPACE_DEPENDENCIES = host-pkgconf libinput libxkbcommon libudev alsa-lib
# The pkg-config crate refuses to cross-compile unless told to. Buildroot's
# pkg-config (PKG_CONFIG, set by TARGET_CONFIGURE_OPTS) already points at staging.
# Snapshots read the database page by page, through sqlite_dbpage: the repo's
# .cargo/config.toml sets this for other builds, but the vendoring hook below
# replaces that file here.
# The build stamp's branch, commit and its time (crates/protocol/build.rs), which
# tools/_vm.sh writes beside the source, since the source here has no .git.
MOXON_USERSPACE_CARGO_ENV = PKG_CONFIG_ALLOW_CROSS=1 LIBSQLITE3_FLAGS=-DSQLITE_ENABLE_DBPAGE_VTAB \
	$(shell cat $(BR2_EXTERNAL_MOXON_PATH)/../build-stamp.env 2>/dev/null) \
	$(MOXON_USERSPACE_RUST_OPT)

# Buildroot builds Rust with the board's C optimization (opt-level 2 here, from
# BR2_OPTIMIZE_2) and no LTO (package/pkg-cargo.mk). Build our workspace at
# opt-level 3 instead: on the Pi 4 it made html-bench's CPU columns about 3% faster
# and costs no build time. These come after Buildroot's on the cargo command line,
# so they win. target-cpu=cortex-a72 measured no gain, so the code stays generic
# aarch64 (which also keeps the binaries running on the Pi 3).
MOXON_USERSPACE_RUST_OPT = CARGO_PROFILE_RELEASE_OPT_LEVEL=3

# Release images (BR2_PACKAGE_MOXON_USERSPACE_LTO) add thin LTO: with it the HTML
# columns were about 7% faster than opt-level 2 on the Pi (opt-level 3 alone: 3%),
# but a clean build takes about 11.5 minutes instead of 5, so development builds
# leave it off. Fat LTO
# (codegen-units 1) was faster still (12%), but six fat-LTO links at once ran the
# 10 GB build VM out of memory; thin LTO peaked at 3.1 GB. drag-bench frames are
# GPU-bound and no setting changed them.
ifeq ($(BR2_PACKAGE_MOXON_USERSPACE_LTO),y)
MOXON_USERSPACE_RUST_OPT += CARGO_PROFILE_RELEASE_LTO=thin
endif

# The device has no window system, so build the compositor with only the KMS
# backend. `session`, `busd` and `osctl` have no features. kms-probe, db-bench,
# js-bench, share-probe and decode-probe (Spikes A/B, C, D, I and #221) and store-bench (the db crate's
# benchmark) are dev tools that hw-report runs to measure new hardware; pdf-bench
# (Spike H) is run by tools/spike-pdf.
MOXON_USERSPACE_BINS = session busd dbd permd secretsd passwordsd ptyd netd btd sysmond backupd importd import-reader pdfd pdf-worker printd page-worker videod audiod maild html-worker jellyfind feedd feed-worker weatherd zimd zim-worker weblited weblite-worker speechd synthd schedd spelld remoted remote-helper computersd chatd-imessage chatd-matrix modeld ocr-worker llm-worker sociald net-fetch osctl app-host compositor kms-probe share-probe decode-probe db-bench js-bench store-bench pdf-bench
MOXON_USERSPACE_CARGO_BUILD_OPTS = \
	-p session -p busd -p dbd -p permd -p secretsd -p passwordsd -p ptyd -p netd -p btd -p sysmond -p backupd -p importd -p pdfd -p printd -p pages -p videod -p audiod -p maild -p jellyfind -p feedd -p weatherd -p zimd -p weblited -p speechd -p synthd -p schedd -p spelld -p remoted -p computersd -p chatd-imessage -p chatd-matrix -p modeld -p sociald -p fetch -p osctl -p db -p app-host \
	-p compositor --no-default-features --features kms \
	-p kms-probe -p share-probe -p decode-probe -p db-bench -p js-bench -p pdf-bench

# Buildroot vendors crates in its download step, which local packages skip, and
# then builds with --offline. Vendor here instead, using Cargo.lock, before the
# build runs. cargo vendor prints the source replacement config that makes the
# offline build use ./vendor.
define MOXON_USERSPACE_VENDOR_CRATES
	mkdir -p $(@D)/.cargo
	cd $(@D) && PATH=$(BR_PATH) CARGO_HOME=$(BR_CARGO_HOME) \
		cargo vendor --locked --versioned-dirs vendor > $(@D)/.cargo/config.toml
endef
MOXON_USERSPACE_PRE_BUILD_HOOKS += MOXON_USERSPACE_VENDOR_CRATES

# The apps that ship with the system, bundled on the host before the build
# (tools/build-image runs tools/build-app.ts; the VM has no Node). At boot,
# `app-host --install` puts them in the database and launches the autostart ones.
# With the test apps option (the QEMU image), fixtures/apps too.
MOXON_USERSPACE_APP_DIRS = $(@D)/apps/*/dist
ifeq ($(BR2_PACKAGE_MOXON_USERSPACE_TEST_APPS),y)
MOXON_USERSPACE_APP_DIRS += $(@D)/fixtures/apps/*/dist
endif

define MOXON_USERSPACE_INSTALL_TARGET_CMDS
	$(foreach bin,$(MOXON_USERSPACE_BINS),
		$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/$(bin) \
			$(TARGET_DIR)/usr/bin/$(bin)
	)
	for d in $(MOXON_USERSPACE_APP_DIRS); do \
		[ -f $$d/manifest.json ] || continue; \
		if [ -f $$d/sources.json ]; then code=sources.json; \
		elif [ -f $$d/app.wasm ]; then code=app.wasm; \
		else continue; fi; \
		name=$$(basename $$(dirname $$d)); \
		$(INSTALL) -D -m 0644 $$d/$$code $(TARGET_DIR)/usr/share/moxon/apps/$$name/$$code; \
		$(INSTALL) -D -m 0644 $$d/manifest.json $(TARGET_DIR)/usr/share/moxon/apps/$$name/manifest.json; \
		for a in $$d/assets/*; do \
			[ -f $$a ] || continue; \
			$(INSTALL) -D -m 0644 $$a $(TARGET_DIR)/usr/share/moxon/apps/$$name/assets/$$(basename $$a); \
		done; \
	done
endef

ifeq ($(BR2_PACKAGE_MOXON_SOFTWARE_VIDEO),y)
MOXON_USERSPACE_DEPENDENCIES += ffmpeg

# What the LGPL asks to come with the library: its licence, and where its source is.
define MOXON_USERSPACE_INSTALL_FFMPEG_LICENSE
	$(INSTALL) -D -m 0644 $(FFMPEG_DIR)/COPYING.LGPLv2.1 $(TARGET_DIR)/usr/share/licenses/ffmpeg/COPYING.LGPLv2.1
	printf '%s\n' \
		"libavcodec and libavutil are from FFmpeg $(FFMPEG_VERSION), under the GNU Lesser" \
		"General Public License, version 2.1 or later (COPYING.LGPLv2.1, beside this file)." \
		"Moxon opens them at run time, so others built to the same interface can replace them." \
		"" \
		"Source: $(FFMPEG_SITE)/$(FFMPEG_SOURCE)" \
		"with the patches in Buildroot $(BR2_VERSION)'s package/ffmpeg, configured with:" \
		"$(call qstrip,$(BR2_PACKAGE_FFMPEG_EXTRACONF))" \
		"and only these decoders: $(call qstrip,$(BR2_PACKAGE_FFMPEG_DECODERS))" \
		> $(TARGET_DIR)/usr/share/licenses/ffmpeg/README
endef
MOXON_USERSPACE_POST_INSTALL_TARGET_HOOKS += MOXON_USERSPACE_INSTALL_FFMPEG_LICENSE
endif

$(eval $(cargo-package))
