//! What the kernel said about the drive, for the message: the lines on USB, disks and
//! file systems from /dev/kmsg, without anything that tells one drive from another.

/// What the helper's own lines start with. They aren't shown.
pub const OURS: &str = "drive-guard:";
/// How many lines the message has room for: the first ones, which say what went wrong.
const LINES: usize = 6;
const LONGEST: usize = 110;

/// The lines worth showing so far.
#[derive(Default)]
pub struct Lines {
    lines: Vec<String>,
}

impl Lines {
    /// Take in a record as /dev/kmsg gives it: `priority,number,time,flags;text`, then
    /// lines of details that start with a space. Whether it's one to show.
    pub fn record(&mut self, record: &str) -> bool {
        let Some((head, rest)) = record.split_once(';') else { return false };
        // The low bits are how bad it is: 4 is a warning, and smaller is worse.
        let level = head.split(',').next().and_then(|p| p.parse::<u32>().ok()).map_or(7, |p| p & 7);
        let text = rest.lines().next().unwrap_or_default();
        if self.lines.len() >= LINES || !about_a_drive(text, level) || identifies(text) {
            return false;
        }
        let line: String = text.chars().filter(|c| matches!(c, ' '..='~')).take(LONGEST).collect();
        // The same read failing again and again says it once.
        let kind = |l: &str| l.split("sector").next().map(str::to_owned);
        if self.lines.iter().any(|l| kind(l) == kind(&line)) {
            return false;
        }
        self.lines.push(line);
        true
    }

    pub fn all(&self) -> &[String] {
        &self.lines
    }
}

fn about_a_drive(text: &str, level: u32) -> bool {
    let starts =
        ["usb ", "xhci", "sd ", "scsi ", "EXT4-fs", "I/O error", "Buffer I/O", "blk_", "nvme", "mmc"];
    let bad =
        ["disconnect", "error", "fail", "offline", "reset", "timed out", "not responding", "cannot", "can't"];
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    // Said after every wake, or about what was written after it.
    let usual = [
        "root hub lost power",
        "-speed USB device",
        "SuperSpeed USB device",
        "Data will be lost",
        "block allocation",
    ];
    !text.starts_with(OURS)
        && !says(&usual)
        && (starts.iter().any(|s| text.starts_with(s)) || text.contains("xhci_hcd"))
        && (level <= 4 || says(&bad))
}

/// Whether a line may hold a serial number or a file system's id, or a file's name.
fn identifies(text: &str) -> bool {
    let lower = text.to_lowercase();
    let long_id = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|w| w.len() >= 12 && w.chars().filter(char::is_ascii_digit).count() >= 4);
    ["serial", "uuid", "comm ", "path ", "name "].iter().any(|w| lower.contains(w)) || long_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_went_wrong_and_nothing_that_identifies_a_drive() {
        let mut lines = Lines::default();
        for r in [
            "6,801,9000000,-;usb 2-1: USB disconnect, device number 2\n SUBSYSTEM=usb\n DEVICE=c189:129\n",
            "6,802,9000001,-;PM: suspend exit\n",
            "4,802,9000001,-;usb usb1: root hub lost power or was reset\n",
            "6,802,9000001,-;usb 1-3: reset high-speed USB device number 3 using xhci_hcd\n",
            "2,802,9000001,-;EXT4-fs (sda4): This should not happen!! Data will be lost\n",
            "3,803,9000002,-;device offline error, dev sda, sector 2048 op 0x0:(READ)\n",
            "3,804,9000003,-;I/O error, dev sda, sector 2048 op 0x0:(READ) flags 0x0\n",
            "3,805,9000004,-;I/O error, dev sda, sector 9216 op 0x0:(READ) flags 0x0\n",
            "2,806,9000005,-;EXT4-fs error (device sda4): __ext4_find_entry:1682: inode #12: comm notes: reading directory\n",
            "2,807,9000006,-;EXT4-fs (sda4): shut down requested (2)\n",
            "6,808,9000007,-;usb 2-1: new SuperSpeed USB device number 3 using xhci_hcd\n",
            "6,809,9000008,-;usb 2-1: SerialNumber: 0123456789AB\n",
            "3,810,9000009,-;usb 2-1: can't read 0123456789AB\n",
            "3,811,9000010,-;drive-guard: the drive is gone\n",
            "nonsense",
        ] {
            lines.record(r);
        }
        assert_eq!(
            lines.all(),
            [
                "usb 2-1: USB disconnect, device number 2",
                "I/O error, dev sda, sector 2048 op 0x0:(READ) flags 0x0",
                "EXT4-fs (sda4): shut down requested (2)",
            ]
        );
    }

    #[test]
    fn keeps_to_the_first_few_and_to_plain_characters() {
        let mut lines = Lines::default();
        for i in 0..20 {
            lines.record(&format!("3,{i},0,-;usb 1-{i}: failed \u{1b}[31m{}", "x ".repeat(200)));
        }
        assert_eq!(lines.all().len(), LINES);
        assert!(lines.all().iter().all(|l| l.len() == LONGEST && !l.contains('\u{1b}')));
    }
}
