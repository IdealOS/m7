#!/bin/sh
set -e
BOARD_DIR="$(dirname "$0")"
# Drivers a PC may need that nothing else would miss until the image is on it: check
# that depmod indexed them (or that they're built in), and that their firmware came
# along. The laptop this board was made for, an IdeaPad 130S-11IGM, comes with any of
# three makers' Wi-Fi.
for m in i915 rtw88_8821ce iwlwifi iwlmvm ath10k_pci btusb snd-hda-intel \
	snd-hda-codec-realtek snd-hda-codec-hdmi i2c-hid-acpi hid-multitouch \
	ideapad-laptop uvcvideo zram; do
	grep -qs "/$m\.ko" "$TARGET_DIR"/lib/modules/*/modules.dep ||
		grep -qs "/$m\.ko" "$TARGET_DIR"/lib/modules/*/modules.builtin || {
		echo "post-image: no $m driver in the image's kernel"
		exit 1
	}
done
for f in 'i915/glk_dmc*' 'i915/glk_guc*' 'i915/glk_huc*' 'rtw88/rtw8821c_fw*' \
	'rtl_bt/rtl8821c_fw*' 'intel/iwlwifi/iwlwifi-9000-*' 'intel/ibt-17-*' \
	'ath10k/QCA9377/hw1.0/board*' 'qca/nvm_usb_00000302*' 'regulatory.db'; do
	# shellcheck disable=SC2086 # a pattern
	ls "$TARGET_DIR"/lib/firmware/$f >/dev/null 2>&1 || {
		echo "post-image: no firmware $f in the image"
		exit 1
	}
done
# GRUB installs its own example menu when it builds; put ours in every time.
install -m 0644 "$BOARD_DIR/grub.cfg" "$BINARIES_DIR/efi-part/EFI/BOOT/grub.cfg"
support/scripts/genimage.sh -c "$BOARD_DIR/genimage.cfg"
