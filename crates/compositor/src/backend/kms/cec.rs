//! HDMI-CEC: the TV goes to standby when the desktop sleeps, and comes back on (on
//! our input) when it wakes.
//!
//! The Pi 4's vc4 HDMI driver has a CEC adapter per port (`/dev/cec0`, `/dev/cec1`).
//! This finds the one wired to the connector the compositor drives (the adapter's
//! connector info names the DRM card and connector), claims a logical address on
//! the CEC bus as a Playback device if nothing has yet, and then sends:
//!
//! - on sleep: `<Standby>` to the TV (logical address 0);
//! - on wake: `<Image View On>` to the TV, then `<Active Source>` to everyone with
//!   our physical address, which also switches the TV to our input.
//!
//! A message with nobody to take it (no TV, or a monitor without CEC, as most PC
//! monitors are) comes back not acknowledged; that's logged and nothing else
//! happens. The display is still turned off through DPMS either way.
//!
//! Claiming an address and sending both block (a send that isn't acknowledged is
//! retried for up to a few hundred milliseconds), so a thread of its own does it and
//! the frame loop only queues requests. Remote keys aren't passed on yet: that needs
//! `CEC_LOG_ADDRS_FL_ALLOW_RC_PASSTHRU` and routing the keys (see issue #173).
//!
//! Plain ioctls through libc, as `share::v4l2` does; the structures are the kernel's
//! (`<linux/cec.h>`), and the tests check every size, offset and ioctl number.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

// --- The kernel's interface (<linux/cec.h>) ----------------------------------------

/// `struct cec_msg`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Msg {
    pub tx_ts: u64,
    pub rx_ts: u64,
    pub len: u32,
    pub timeout: u32,
    pub sequence: u32,
    pub flags: u32,
    pub msg: [u8; 16],
    pub reply: u8,
    pub rx_status: u8,
    pub tx_status: u8,
    pub tx_arb_lost_cnt: u8,
    pub tx_nack_cnt: u8,
    pub tx_low_drive_cnt: u8,
    pub tx_error_cnt: u8,
}

/// `struct cec_log_addrs`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LogAddrs {
    pub log_addr: [u8; 4],
    pub log_addr_mask: u16,
    pub cec_version: u8,
    pub num_log_addrs: u8,
    pub vendor_id: u32,
    pub flags: u32,
    pub osd_name: [u8; 15],
    pub primary_device_type: [u8; 4],
    pub log_addr_type: [u8; 4],
    pub all_device_types: [u8; 4],
    pub features: [[u8; 12]; 4],
}

/// `struct cec_connector_info`: a type, then a union of the DRM card and connector
/// (two `u32`s) and 16 `u32`s of padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConnectorInfo {
    pub kind: u32,
    pub raw: [u32; 16],
}

impl ConnectorInfo {
    /// The DRM card number and connector id, if the adapter is tied to a DRM
    /// connector.
    fn drm(&self) -> Option<(u32, u32)> {
        (self.kind == CONNECTOR_TYPE_DRM).then_some((self.raw[0], self.raw[1]))
    }
}

pub const CONNECTOR_TYPE_DRM: u32 = 1;
pub const LOG_ADDR_TYPE_PLAYBACK: u8 = 3;
pub const PRIM_DEVTYPE_PLAYBACK: u8 = 4;
pub const ALL_DEVTYPE_PLAYBACK: u8 = 0x10;
pub const CEC_VERSION_2_0: u8 = 6;
pub const VENDOR_ID_NONE: u32 = 0xffff_ffff;
pub const PHYS_ADDR_INVALID: u16 = 0xffff;

/// Logical addresses.
pub const LA_TV: u8 = 0;
pub const LA_UNREGISTERED: u8 = 0xf;
pub const LA_BROADCAST: u8 = 0xf;

/// Messages.
pub const MSG_IMAGE_VIEW_ON: u8 = 0x04;
pub const MSG_STANDBY: u8 = 0x36;
pub const MSG_ACTIVE_SOURCE: u8 = 0x82;

/// `cec_msg.tx_status` bits.
pub const TX_STATUS_OK: u8 = 1 << 0;
pub const TX_STATUS_ARB_LOST: u8 = 1 << 1;
pub const TX_STATUS_NACK: u8 = 1 << 2;
pub const TX_STATUS_LOW_DRIVE: u8 = 1 << 3;
pub const TX_STATUS_ERROR: u8 = 1 << 4;
pub const TX_STATUS_TIMEOUT: u8 = 1 << 7;

const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;

/// `_IOC(dir, 'a', nr, size)`.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    dir << 30 | (size as u64) << 16 | (b'a' as u64) << 8 | nr
}
const fn ior<T>(nr: u64) -> u64 {
    ioc(IOC_READ, nr, size_of::<T>())
}
const fn iowr<T>(nr: u64) -> u64 {
    ioc(IOC_READ | IOC_WRITE, nr, size_of::<T>())
}

pub const CEC_ADAP_G_PHYS_ADDR: u64 = ior::<u16>(1);
pub const CEC_ADAP_G_LOG_ADDRS: u64 = ior::<LogAddrs>(3);
pub const CEC_ADAP_S_LOG_ADDRS: u64 = iowr::<LogAddrs>(4);
pub const CEC_TRANSMIT: u64 = iowr::<Msg>(5);
pub const CEC_ADAP_G_CONNECTOR_INFO: u64 = ior::<ConnectorInfo>(10);

// --- Messages ------------------------------------------------------------------------

/// A message from `from` to `to`: the header byte, then `body`.
fn message(from: u8, to: u8, body: &[u8]) -> Msg {
    let mut m = Msg { len: 1 + body.len() as u32, ..Msg::default() };
    m.msg[0] = (from << 4) | (to & 0xf);
    m.msg[1..=body.len()].copy_from_slice(body);
    m
}

/// `<Standby>` to the TV.
pub fn standby(from: u8) -> Msg {
    message(from, LA_TV, &[MSG_STANDBY])
}

/// `<Image View On>` to the TV: it turns on, if it was in standby.
pub fn image_view_on(from: u8) -> Msg {
    message(from, LA_TV, &[MSG_IMAGE_VIEW_ON])
}

/// `<Active Source>` to everyone, with our physical address: the TV switches to it.
pub fn active_source(from: u8, phys: u16) -> Msg {
    message(from, LA_BROADCAST, &[MSG_ACTIVE_SOURCE, (phys >> 8) as u8, phys as u8])
}

/// The addresses to claim: one, a Playback device's, named "IdealOS" on the TV.
pub fn playback() -> LogAddrs {
    let mut las = LogAddrs {
        num_log_addrs: 1,
        cec_version: CEC_VERSION_2_0,
        vendor_id: VENDOR_ID_NONE,
        ..LogAddrs::default()
    };
    las.osd_name[..7].copy_from_slice(b"IdealOS");
    las.primary_device_type[0] = PRIM_DEVTYPE_PLAYBACK;
    las.log_addr_type[0] = LOG_ADDR_TYPE_PLAYBACK;
    las.all_device_types[0] = ALL_DEVTYPE_PLAYBACK;
    las
}

/// A physical address as CEC writes it: `1.0.0.0`.
pub fn phys_text(pa: u16) -> String {
    format!("{}.{}.{}.{}", pa >> 12, (pa >> 8) & 0xf, (pa >> 4) & 0xf, pa & 0xf)
}

/// What a send's `tx_status` says, in words.
pub fn tx_text(status: u8) -> &'static str {
    if status & TX_STATUS_OK != 0 {
        "acknowledged"
    } else if status & TX_STATUS_NACK != 0 {
        "not acknowledged (nothing on the bus took it)"
    } else if status & TX_STATUS_ARB_LOST != 0 {
        "lost arbitration to another sender"
    } else if status & TX_STATUS_LOW_DRIVE != 0 {
        "the bus was held low"
    } else if status & TX_STATUS_TIMEOUT != 0 {
        "timed out"
    } else if status & TX_STATUS_ERROR != 0 {
        "failed"
    } else {
        "of unknown outcome"
    }
}

// --- The adapter ---------------------------------------------------------------------

/// An open CEC adapter, blocking.
struct Adapter {
    file: File,
    path: String,
}

impl Adapter {
    /// The adapter tied to DRM card `card` and connector `connector`, if any.
    fn find(card: u32, connector: u32) -> Result<Adapter, String> {
        let mut paths: Vec<String> = std::fs::read_dir("/dev")
            .map_err(|e| format!("/dev: {e}"))?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.strip_prefix("cec").is_some_and(|n| n.parse::<u32>().is_ok()))
            .map(|name| format!("/dev/{name}"))
            .collect();
        paths.sort();
        if paths.is_empty() {
            return Err("no CEC adapters".into());
        }
        for path in paths {
            let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            let adapter = Adapter { file, path };
            let mut info = ConnectorInfo::default();
            if adapter.ioctl(CEC_ADAP_G_CONNECTOR_INFO, &mut info).is_ok()
                && info.drm() == Some((card, connector))
            {
                return Ok(adapter);
            }
        }
        Err(format!("no CEC adapter on card {card}'s connector {connector}"))
    }

    fn ioctl<T>(&self, request: u64, arg: &mut T) -> std::io::Result<()> {
        loop {
            // SAFETY: `request` encodes `size_of::<T>()`, and `arg` is a live `T`.
            let r = unsafe { libc::ioctl(self.file.as_raw_fd(), request as _, arg as *mut T) };
            if r >= 0 {
                return Ok(());
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    fn log_addrs(&self) -> Result<LogAddrs, String> {
        let mut las = LogAddrs::default();
        self.ioctl(CEC_ADAP_G_LOG_ADDRS, &mut las)
            .map_err(|e| format!("{}: get addresses: {e}", self.path))?;
        Ok(las)
    }

    /// Claim a Playback device's address, unless addresses are already set (by a
    /// compositor that ran before: they outlive the file). Blocks until claimed, or
    /// returns at once while the display has no physical address; the kernel claims
    /// it when one appears.
    fn claim(&self) -> Result<(), String> {
        if self.log_addrs()?.num_log_addrs > 0 {
            return Ok(());
        }
        let mut las = playback();
        self.ioctl(CEC_ADAP_S_LOG_ADDRS, &mut las)
            .map_err(|e| format!("{}: claim an address: {e}", self.path))
    }

    fn phys_addr(&self) -> u16 {
        let mut pa = PHYS_ADDR_INVALID;
        let _ = self.ioctl(CEC_ADAP_G_PHYS_ADDR, &mut pa);
        pa
    }

    /// Our logical address, or Unregistered while none is claimed.
    fn from(&self) -> u8 {
        match self.log_addrs() {
            Ok(las) if las.num_log_addrs > 0 && las.log_addr[0] != LA_UNREGISTERED => las.log_addr[0],
            _ => LA_UNREGISTERED,
        }
    }

    /// Send `msg` and wait for the outcome, which is logged as `what`.
    fn send(&self, mut msg: Msg, what: &str) {
        match self.ioctl(CEC_TRANSMIT, &mut msg) {
            Ok(()) => log::info!("cec: {what}: {}", tx_text(msg.tx_status)),
            Err(e) => log::warn!("cec: {what}: {}: {e}", self.path),
        }
    }
}

// --- The worker ----------------------------------------------------------------------

enum Ask {
    Standby,
    Wake,
}

/// The CEC thread, for the frame loop: requests go to it and never block.
pub struct Cec {
    asks: Sender<Ask>,
}

impl Cec {
    /// Start the thread for DRM card `card`'s connector `connector`. It finds the
    /// adapter and claims an address; if there is none it says so once and then
    /// ignores requests.
    pub fn start(card: u32, connector: u32) -> Cec {
        let (asks, rx) = mpsc::channel();
        let spawned = thread::Builder::new().name("cec".into()).spawn(move || serve(card, connector, rx));
        if let Err(e) = spawned {
            log::warn!("cec: can't start its thread: {e}");
        }
        Cec { asks }
    }

    /// Ask the TV to go to standby.
    pub fn standby(&self) {
        let _ = self.asks.send(Ask::Standby);
    }

    /// Ask the TV to turn on and switch to our input.
    pub fn wake(&self) {
        let _ = self.asks.send(Ask::Wake);
    }
}

fn serve(card: u32, connector: u32, asks: Receiver<Ask>) {
    let adapter = match Adapter::find(card, connector) {
        Ok(a) => a,
        Err(e) => {
            log::info!("cec: {e}; the TV won't follow sleep");
            return;
        }
    };
    match adapter.claim() {
        Ok(()) => match adapter.log_addrs() {
            Ok(las) if las.num_log_addrs > 0 => log::info!(
                "cec: {} at {}, logical address {}",
                adapter.path,
                phys_text(adapter.phys_addr()),
                las.log_addr[0]
            ),
            _ => log::info!("cec: {}: no address yet (no physical address from the display)", adapter.path),
        },
        Err(e) => log::warn!("cec: {e}"),
    }
    // Ends when the frame loop drops its Cec.
    for ask in asks {
        let from = adapter.from();
        match ask {
            Ask::Standby => adapter.send(standby(from), "standby to the TV"),
            Ask::Wake => {
                adapter.send(image_view_on(from), "image view on to the TV");
                let phys = adapter.phys_addr();
                if from != LA_UNREGISTERED && phys != PHYS_ADDR_INVALID {
                    adapter.send(active_source(from, phys), "active source");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    // Values printed by a C program built against <linux/cec.h> (the build VM's
    // kernel headers, Ubuntu 24.04 on aarch64; this part of the interface hasn't
    // changed since, and the Pi image's kernel declares it the same way).
    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        assert_eq!(CEC_ADAP_G_PHYS_ADDR, 0x8002_6101);
        assert_eq!(CEC_ADAP_G_LOG_ADDRS, 0x805c_6103);
        assert_eq!(CEC_ADAP_S_LOG_ADDRS, 0xc05c_6104);
        assert_eq!(CEC_TRANSMIT, 0xc038_6105);
        assert_eq!(CEC_ADAP_G_CONNECTOR_INFO, 0x8044_610a);
    }

    #[test]
    fn layouts_match_the_kernel_headers() {
        assert_eq!(size_of::<Msg>(), 56);
        assert_eq!(offset_of!(Msg, len), 16);
        assert_eq!(offset_of!(Msg, msg), 32);
        assert_eq!(offset_of!(Msg, tx_status), 50);
        assert_eq!(size_of::<LogAddrs>(), 92);
        assert_eq!(offset_of!(LogAddrs, vendor_id), 8);
        assert_eq!(offset_of!(LogAddrs, osd_name), 16);
        assert_eq!(offset_of!(LogAddrs, primary_device_type), 31);
        assert_eq!(offset_of!(LogAddrs, log_addr_type), 35);
        assert_eq!(offset_of!(LogAddrs, all_device_types), 39);
        assert_eq!(offset_of!(LogAddrs, features), 43);
        assert_eq!(size_of::<ConnectorInfo>(), 68);
    }

    #[test]
    fn messages_are_framed_as_cec_says() {
        let m = standby(4);
        assert_eq!((m.len, &m.msg[..2]), (2, &[0x40, 0x36][..]));
        let m = image_view_on(LA_UNREGISTERED);
        assert_eq!((m.len, &m.msg[..2]), (2, &[0xf0, 0x04][..]));
        let m = active_source(4, 0x1000);
        assert_eq!((m.len, &m.msg[..4]), (4, &[0x4f, 0x82, 0x10, 0x00][..]));
    }

    #[test]
    fn claims_one_playback_address_named_idealos() {
        let las = playback();
        assert_eq!(las.num_log_addrs, 1);
        assert_eq!(&las.osd_name[..8], b"IdealOS\0");
        assert_eq!((las.log_addr_type[0], las.primary_device_type[0]), (3, 4));
        assert_eq!(las.flags, 0, "remote keys aren't passed through yet");
    }

    #[test]
    fn connector_info_and_addresses_read_as_text() {
        let mut info = ConnectorInfo { kind: CONNECTOR_TYPE_DRM, ..ConnectorInfo::default() };
        info.raw[0] = 1;
        info.raw[1] = 42;
        assert_eq!(info.drm(), Some((1, 42)));
        assert_eq!(ConnectorInfo::default().drm(), None);
        assert_eq!(phys_text(0x1000), "1.0.0.0");
        assert_eq!(phys_text(0x2130), "2.1.3.0");
        assert_eq!(tx_text(TX_STATUS_OK), "acknowledged");
        assert!(tx_text(TX_STATUS_NACK | TX_STATUS_ERROR).starts_with("not acknowledged"));
    }
}
