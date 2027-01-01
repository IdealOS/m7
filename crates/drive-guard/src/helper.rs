//! The helper itself. Until it's ready it may use the drive; after that, never: what it
//! opens is in the kernel's own file systems (/dev, /proc and /sys).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use crate::drive::Source;
use crate::facts::Story;
use crate::input::{Device, Did, Kind, SIZE};
use crate::kernel_log::{Lines, OURS};
use crate::message::{Fonts, Message, Next, draw};
use crate::power::{Power, around};
use crate::screen::Screen;
use crate::start::{FINE, READY};
use crate::watch::{Act, Around, Drive, Watch, Why};

/// How often it looks at things while it waits.
const TICK: Duration = Duration::from_millis(50);
/// How often it looks whether the computer has woken. Until the drive is opened again other
/// programs may fail to read it (see `drive`), so it's quick; it's for a few seconds only.
const ASLEEP: Duration = Duration::from_millis(1);
/// A read that takes longer than this hasn't answered.
const SLOW: Duration = Duration::from_secs(2);
/// Input this soon after the message is up isn't meant for it: what woke the computer, say.
const GRACE: Duration = Duration::from_secs(1);
/// How long the message that the firmware couldn't be asked stays up before the restart.
const READ_THIS: Duration = Duration::from_secs(8);

pub fn run(compositor: Option<u32>, before: Vec<String>) {
    let prepared = prepare(before);
    let (mut helper, source) = match prepared {
        Ok(p) => p,
        Err(e) => return println!("{e}"),
    };
    println!("{READY}");
    let _ = std::io::stdout().flush();
    helper.asleep = wait_for_the_wake();
    let woke = Instant::now();
    helper.woke = woke;
    let answers = match source.watch() {
        Ok(a) => a,
        // Without a check, things are as they were without a helper.
        Err(e) => return println!("{e}"),
    };
    let mut watch = Watch::new(woke);
    let (mut drive, mut heard) = (Drive::Silent, woke);
    let mut failed = false;
    let mut screen: Option<Shown> = None;
    loop {
        match answers.try_recv() {
            Ok(answer) => {
                if answer != Drive::Fine && !failed {
                    helper
                        .note(&format!("the drive Moxon runs from doesn't answer after waking: {answer:?}"));
                    failed = true;
                }
                (drive, heard) = (answer, Instant::now());
            }
            Err(TryRecvError::Empty) if heard.elapsed() > SLOW => drive = Drive::Silent,
            Err(_) => {}
        }
        helper.hear_kernel();
        let around = around();
        match watch.step(drive, around, Instant::now()) {
            Act::Wait => {}
            Act::GoOn => {
                let ms = woke.elapsed().as_millis();
                return println!("{FINE} after {ms} ms{}", helper.story.in_short());
            }
            Act::Tell => {
                helper.note("it isn't coming back; showing the message");
                stop_the_rest(compositor);
                screen = Some(Shown::new());
            }
            Act::TurnOff(why) => {
                helper.note(match why {
                    Why::LidClosed => {
                        "turning off: the lid is closed, the drive is gone and there's no charger"
                    }
                    Why::Battery => "turning off: the battery is nearly empty",
                });
                helper.power.turn_off();
            }
        }
        match &mut screen {
            Some(shown) => shown.turn(&mut helper, around),
            // Quick while there's a chance the drive is fine, as the desktop waits for this.
            None => std::thread::sleep(if failed { TICK } else { Duration::from_millis(2) }),
        }
    }
}

/// All it needs but the drive.
struct Ready {
    power: Power,
    fonts: Fonts,
    kernel: Option<File>,
    lines: Lines,
    usb: bool,
    /// What happened, for the message.
    story: Story,
    /// What the helpers said at the wakes before this.
    before: Vec<String>,
    asleep: Duration,
    woke: Instant,
}

/// Open and read everything, then keep it all in memory.
fn prepare(before: Vec<String>) -> Result<(Ready, Source), String> {
    // First, while there's one thread.
    let power = Power::open();
    let source = Source::open()?;
    let kernel = File::options().read(true).write(true).custom_flags(libc::O_NONBLOCK).open("/dev/kmsg");
    let mut kernel = kernel.ok();
    if let Some(k) = &mut kernel {
        // From here on: the records so far are about other things.
        let _ = k.seek(SeekFrom::End(0));
    }
    let ready = Ready {
        power,
        fonts: Fonts::load()?,
        kernel,
        lines: Lines::default(),
        usb: source.port.is_some(),
        story: Story::new(source.port.clone()),
        before,
        asleep: Duration::ZERO,
        woke: Instant::now(),
    };
    // All of it, used yet or not: the program, its libraries and what it asks for later.
    // SAFETY: takes flags only.
    if unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } != 0 {
        return Err(format!("the helper can't stay in memory: {}", std::io::Error::last_os_error()));
    }
    Ok((ready, source))
}

impl Ready {
    /// Put a line in the kernel's log, which a serial port may show.
    fn note(&mut self, line: &str) {
        if let Some(k) = &mut self.kernel {
            let _ = k.write_all(format!("<3>{OURS} {line}\n").as_bytes());
        }
    }

    /// Take in what the kernel said since.
    fn hear_kernel(&mut self) {
        let Some(k) = &mut self.kernel else { return };
        let mut record = [0; 8192];
        // One record a read. Ones lost to newer ones are an error that passes.
        for _ in 0..200 {
            match k.read(&mut record) {
                Ok(n) => {
                    let record = String::from_utf8_lossy(&record[..n]);
                    self.lines.record(&record);
                    self.story.record(&record, self.woke.elapsed());
                }
                Err(e) if e.raw_os_error() == Some(libc::EPIPE) => {}
                Err(_) => break,
            }
        }
    }
}

/// Wait until the computer has slept, or session says it's awake. Returns how long it slept.
fn wait_for_the_wake() -> Duration {
    // Ahead of every program that wakes with it.
    // SAFETY: a sched_param is numbers, for which 0 will do (one C library has more of them
    // than another), and it's valid for the call. Refused, this only takes its turn.
    unsafe {
        let mut first: libc::sched_param = std::mem::zeroed();
        first.sched_priority = 50;
        libc::sched_setscheduler(0, libc::SCHED_FIFO, &first);
    }
    let before = slept();
    loop {
        let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd, for the length of the call.
        let told = unsafe { libc::poll(&mut fd, 1, ASLEEP.as_millis() as libc::c_int) } > 0;
        let asleep = slept().saturating_sub(before);
        if told || asleep > Duration::from_millis(100) {
            return asleep;
        }
    }
}

/// How long the computer has slept since it started.
fn slept() -> Duration {
    let read = |clock| {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `t` is a valid timespec to write to, and both clocks always exist.
        unsafe { libc::clock_gettime(clock, &mut t) };
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let awake = read(libc::CLOCK_MONOTONIC);
    read(libc::CLOCK_BOOTTIME).saturating_sub(awake)
}

/// Stop every program but this one, so that none starts another or fights for the screen,
/// and end the compositor, which has it.
fn stop_the_rest(compositor: Option<u32>) {
    // SAFETY: plain signals. To -1, they go to all but init and this program.
    unsafe {
        libc::kill(-1, libc::SIGSTOP);
        if let Some(pid) = compositor {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

/// The message on the screen, and the input.
struct Shown {
    screen: Option<Screen>,
    /// The screen couldn't be taken, and that's been said.
    said: bool,
    drawn: Option<(Message, Option<(f32, f32)>)>,
    button: crate::message::Rect,
    devices: BTreeMap<PathBuf, (File, Device)>,
    looked: Option<Instant>,
    since: Instant,
    /// Where the pointer is, each way from 0 to 1. It shows once it's moved.
    pointer: (f32, f32),
    moved: bool,
    held: bool,
}

impl Shown {
    fn new() -> Shown {
        Shown {
            screen: None,
            said: false,
            drawn: None,
            button: crate::message::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 },
            devices: BTreeMap::new(),
            looked: None,
            since: Instant::now(),
            pointer: (0.5, 0.5),
            moved: false,
            held: false,
        }
    }

    /// One round: draw what's new, then wait a little for input and do what it says.
    fn turn(&mut self, helper: &mut Ready, around: Around) {
        let next = if helper.power.can_choose().is_ok() { Next::Moxon } else { Next::MaybeAnother };
        let lines = helper.lines.all().to_vec();
        let facts = helper.story.tell(helper.asleep, &helper.before);
        let message = Message { usb: helper.usb, next, restarting: false, facts, lines };
        self.light(helper, around.lid_closed);
        self.draw(helper, &message);
        if !self.input() {
            return;
        }
        let chosen = helper.power.choose();
        helper.note(&match &chosen {
            Ok(said) => format!("restarting, as asked to. {said}"),
            Err(e) => format!("restarting, as asked to. The firmware chooses what starts next: {e}"),
        });
        let next = if chosen.is_ok() { Next::Moxon } else { Next::MaybeAnother };
        let told = message.next == next;
        self.draw(helper, &Message { next, restarting: true, ..message });
        if !told {
            std::thread::sleep(READ_THIS);
        }
        helper.power.restart();
    }

    /// Have the screen, on or off as the lid is.
    fn light(&mut self, helper: &mut Ready, lid_closed: bool) {
        if self.screen.is_none() {
            // The compositor may take a moment to end.
            match Screen::take() {
                Ok(s) => {
                    helper.note(&format!("it has the screen, {:?}", s.sizes()));
                    self.screen = Some(s);
                }
                Err(e) => {
                    if !std::mem::replace(&mut self.said, true) {
                        helper.note(&format!("no screen yet: {e}"));
                    }
                    return;
                }
            }
        }
        let Some(screen) = &mut self.screen else { return };
        match screen.light(lid_closed) {
            Ok(false) => {}
            Ok(true) => {
                let lit = screen.lit();
                helper.note(if lit {
                    "the message is on the screen"
                } else {
                    "the lid is closed: the screen is off"
                });
                // What opened the lid isn't meant for the message, and some displays
                // forget what they showed.
                (self.since, self.drawn) = (Instant::now(), None);
            }
            Err(e) => {
                if !std::mem::replace(&mut self.said, true) {
                    helper.note(&e);
                }
            }
        }
    }

    fn draw(&mut self, helper: &mut Ready, message: &Message) {
        let now = Some((message.clone(), self.moved.then_some(self.pointer)));
        if self.drawn == now {
            return;
        }
        let Some(screen) = &mut self.screen else { return };
        for (i, size) in screen.sizes().into_iter().enumerate() {
            let at = (self.pointer.0 * size.0 as f32, self.pointer.1 * size.1 as f32);
            let (picture, button) = draw(&helper.fonts, message, size, (self.moved && i == 0).then_some(at));
            if let Err(e) = screen.show(i, &picture) {
                helper.note(&e);
            }
            if i == 0 {
                self.button = crate::message::Rect {
                    x: button.x / size.0 as f32,
                    y: button.y / size.1 as f32,
                    w: button.w / size.0 as f32,
                    h: button.h / size.1 as f32,
                };
            }
        }
        self.drawn = now;
    }

    /// Wait up to a tick for input. Whether the button was pressed, one way or another.
    fn input(&mut self) -> bool {
        // Devices come and go: a keyboard plugged in again, say.
        if self.looked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            self.looked = Some(Instant::now());
            self.find_devices();
        }
        let mut fds: Vec<libc::pollfd> = self
            .devices
            .values()
            .map(|(f, _)| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 })
            .collect();
        // SAFETY: as many valid pollfds as it's told, for the length of the call.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, TICK.as_millis() as libc::c_int) };
        let (now, mut did) = (Instant::now(), Vec::new());
        self.devices.retain(|_, (file, device)| {
            let mut events = [0; SIZE * 64];
            let mut these = Vec::new();
            let there = loop {
                match file.read(&mut events) {
                    Ok(0) => break false,
                    Ok(n) => {
                        for e in events[..n].as_chunks::<SIZE>().0 {
                            these.extend(device.event(e, now));
                        }
                    }
                    Err(e) => break e.kind() == std::io::ErrorKind::WouldBlock,
                }
            };
            // Where a finger landed may come after that it did.
            these.sort_by_key(|d| matches!(d, Did::Down | Did::Up));
            did.extend(these);
            there
        });
        // Keys a closed lid presses aren't an answer.
        let heed = self.screen.as_ref().is_some_and(Screen::lit) && self.since.elapsed() > GRACE;
        did.into_iter().any(|d| self.apply(d, heed))
    }

    fn apply(&mut self, did: Did, heed: bool) -> bool {
        let wide = self.screen.as_ref().map_or(1.0, |s| {
            let (w, h) = s.sizes()[0];
            w as f32 / h as f32
        });
        let (x, y) = self.pointer;
        match did {
            Did::By(dx, dy) => self.pointer = ((x + dx).clamp(0.0, 1.0), (y + dy * wide).clamp(0.0, 1.0)),
            Did::To(to_x, to_y) => self.pointer = (to_x.unwrap_or(x), to_y.unwrap_or(y)),
            Did::Down => self.held = heed && self.button.has(self.pointer),
            Did::Up => return std::mem::take(&mut self.held) && self.button.has(self.pointer),
            Did::Press => return heed,
        }
        self.moved |= heed;
        false
    }

    fn find_devices(&mut self) {
        for entry in std::fs::read_dir("/dev/input").into_iter().flatten().flatten() {
            let path = entry.path();
            if !entry.file_name().to_string_lossy().starts_with("event") || self.devices.contains_key(&path) {
                continue;
            }
            if let Ok(file) = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(&path) {
                let device = Device::new(kind(&file));
                self.devices.insert(path, (file, device));
            }
        }
    }
}

/// How the device open as `file` points.
fn kind(file: &File) -> Kind {
    const ABS: usize = 3;
    const KEY: usize = 1;
    const FINGER: usize = 0x145;
    // EVIOCGBIT(type, size) and EVIOCGABS(axis), from linux/input.h.
    let ioctl = |number: usize, size: usize, to: *mut libc::c_void| {
        let request = (2 << 30) | (size << 16) | ((b'E' as usize) << 8) | number;
        // SAFETY: the kernel writes at most `size` bytes, which `to` has room for.
        unsafe { libc::ioctl(file.as_raw_fd(), request as libc::Ioctl, to) >= 0 }
    };
    let mut axes = [0u8; 8];
    let mut keys = [0u8; 96];
    ioctl(0x20 + ABS, axes.len(), axes.as_mut_ptr().cast());
    ioctl(0x20 + KEY, keys.len(), keys.as_mut_ptr().cast());
    if axes[0] & 3 != 3 {
        return Kind::Relative;
    }
    let range = |axis: usize| {
        // value, lowest, highest, and three more.
        let mut about = [0i32; 6];
        ioctl(0x40 + axis, 24, about.as_mut_ptr().cast());
        (about[1], about[2])
    };
    let ranges = [range(0), range(1)];
    if keys[FINGER / 8] & (1 << (FINGER % 8)) != 0 { Kind::Touchpad(ranges) } else { Kind::Absolute(ranges) }
}
