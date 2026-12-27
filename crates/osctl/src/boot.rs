//! `osctl boot (status | tryboot)`: the Pi 4's two root slots, for
//! `tools/update-pi` (a dev-image tool; see it for the whole update).
//!
//! The firmware's tryboot boots `tryboot.txt` instead of `config.txt` for one
//! boot only: the next restart, or a power cycle, is back to `config.txt`. The
//! one-shot flag is set through the VideoCore mailbox (`/dev/vcio`); the kernel
//! keeps it through an ordinary `reboot`, which shuts down cleanly (it only
//! overwrites the flags when the reboot itself names some).

use std::fs::OpenOptions;
use std::os::fd::AsRawFd;

/// The mailbox property call, `_IOWR(100, 0, char *)`.
const IOCTL_MBOX_PROPERTY: libc::c_ulong = 0xC008_6400;
const GET_REBOOT_FLAGS: u32 = 0x0003_0064;
const SET_REBOOT_FLAGS: u32 = 0x0003_8064;
/// The flag that makes the next boot a tryboot.
const TRYBOOT: u32 = 0x1;

/// One mailbox property call with one 32-bit value: the value it answers.
fn property(tag: u32, value: u32) -> Result<u32, String> {
    let vcio = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/vcio")
        .map_err(|e| format!("can't open /dev/vcio (a Raspberry Pi, as root?): {e}"))?;
    // Size, request, then the tag: its id, value size, request size, value; then
    // the end tag.
    let mut buf: [u32; 7] = [7 * 4, 0, tag, 4, 4, value, 0];
    // SAFETY: the ioctl reads and writes the buffer, whose size is its first word.
    let r = unsafe { libc::ioctl(vcio.as_raw_fd(), IOCTL_MBOX_PROPERTY, buf.as_mut_ptr()) };
    if r < 0 {
        return Err(format!("the mailbox call failed: {}", std::io::Error::last_os_error()));
    }
    if buf[1] != 0x8000_0000 {
        return Err(format!("the firmware refused the call ({:#x})", buf[1]));
    }
    Ok(buf[5])
}

/// A device tree property under the bootloader's node, as a big-endian number.
fn bootloader(name: &str) -> Option<u32> {
    let bytes = std::fs::read(format!("/sys/firmware/devicetree/base/chosen/bootloader/{name}")).ok()?;
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// The partition the kernel mounted as root, from its command line.
fn root() -> Option<String> {
    let cmdline = std::fs::read_to_string("/proc/cmdline").ok()?;
    cmdline.split_whitespace().rev().find_map(|w| w.strip_prefix("root=")).map(str::to_owned)
}

/// The slot a root partition is: the Pi's by name, the PC image's by the partition
/// UUIDs in `image/board/x86_64/genimage.cfg`.
fn slot(root: &str) -> &'static str {
    match root {
        "/dev/mmcblk0p2" | "PARTUUID=1dea105a-0000-4000-8000-00000000000a" => "a",
        "/dev/mmcblk0p3" | "PARTUUID=1dea105a-0000-4000-8000-00000000000b" => "b",
        _ => "unknown",
    }
}

/// Print the boot state as `key=value` lines: `root`, `slot` (a or b), `tryboot`
/// (whether this boot was one) and `next_tryboot` (whether the next will be).
pub fn status(out: &mut impl std::io::Write) -> Result<(), String> {
    let root = root().unwrap_or_default();
    let slot = slot(&root);
    let this = bootloader("tryboot").map(|t| t != 0);
    let next = property(GET_REBOOT_FLAGS, 0).map(|f| f & TRYBOOT != 0);
    let show = |b: Option<bool>| match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    writeln!(out, "root={root}\nslot={slot}\ntryboot={}\nnext_tryboot={}", show(this), show(next.ok()))
        .map_err(|e| e.to_string())
}

/// Make the next boot (only) a tryboot. It doesn't reboot: `reboot` does, cleanly.
pub fn tryboot(out: &mut impl std::io::Write) -> Result<(), String> {
    let flags = property(GET_REBOOT_FLAGS, 0)?;
    property(SET_REBOOT_FLAGS, flags | TRYBOOT)?;
    if property(GET_REBOOT_FLAGS, 0)? & TRYBOOT == 0 {
        return Err("the firmware didn't keep the tryboot flag".into());
    }
    writeln!(out, "The next boot is a tryboot (tryboot.txt), once.").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::slot;

    #[test]
    fn slots_of_the_pi_and_the_pc() {
        assert_eq!(slot("/dev/mmcblk0p2"), "a");
        assert_eq!(slot("/dev/mmcblk0p3"), "b");
        // The PC's as its genimage.cfg and grub.cfg have them.
        let disk = include_str!("../../../image/board/x86_64/genimage.cfg");
        let menu = include_str!("../../../image/board/x86_64/grub.cfg");
        for (id, name) in
            [("1dea105a-0000-4000-8000-00000000000a", "a"), ("1dea105a-0000-4000-8000-00000000000b", "b")]
        {
            assert!(disk.contains(id));
            assert_eq!(slot(&format!("PARTUUID={id}")), name);
        }
        assert!(menu.contains("root=PARTUUID=1dea105a-0000-4000-8000-00000000000a "));
        assert_eq!(slot("/dev/sda2"), "unknown");
    }
}
