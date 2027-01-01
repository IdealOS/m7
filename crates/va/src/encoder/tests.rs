//! Pictures through a stand-in for libva and its driver, which codes nothing but checks
//! what it's told: that a picture refers to the one before it, where that is.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::sys::{ConfigAttrib, Display, Lib, Status, SurfaceAttrib};

const STRIDE: usize = 64;

#[derive(Default)]
struct Driver {
    next: Id,
    /// Everything made and not destroyed, by what it is.
    made: HashMap<Id, &'static str>,
    buffers: HashMap<Id, (c_int, Vec<u8>)>,
    /// The image's memory, and what was last put in the surface that's coded.
    memory: Vec<u8>,
    put: Vec<u8>,
    /// The picture each surface has what decoding gives of: its `frame_num` and order.
    holds: HashMap<Id, (u32, i32)>,
    /// What's coded: the headers it was given, one after another.
    coded: Vec<u8>,
    segments: Vec<e::Coded>,
    given: Vec<Vec<c_int>>,
    status: u32,
    /// What it can't do.
    without: &'static str,
    displays: i32,
}

thread_local! {
    static DRIVER: RefCell<Driver> = RefCell::default();
}

fn driver<T>(f: impl FnOnce(&mut Driver) -> T) -> T {
    DRIVER.with(|d| f(&mut d.borrow_mut()))
}

impl Driver {
    fn make(&mut self, what: &'static str) -> Id {
        self.next += 1;
        self.made.insert(self.next, what);
        self.next
    }

    fn destroy(&mut self, id: Id, what: &str) -> Status {
        assert_eq!(self.made.remove(&id), Some(what));
        0
    }

    fn answer(&self, what: &str) -> Status {
        i32::from(self.without == what)
    }
}

/// The structure a buffer was filled with.
fn read<T: Clone>(bytes: &[u8]) -> T {
    assert_eq!(bytes.len(), size_of::<T>());
    // SAFETY: written from one of these; all are plain numbers.
    unsafe { bytes.as_ptr().cast::<T>().read_unaligned() }
}

extern "C" fn get_display(_: c_int) -> Display {
    8 as Display
}
extern "C" fn initialize(_: Display, _: *mut c_int, _: *mut c_int) -> Status {
    driver(|d| d.displays += 1);
    0
}
extern "C" fn terminate(_: Display) -> Status {
    driver(|d| d.displays -= 1);
    0
}
extern "C" fn text(_: Status) -> *const std::ffi::c_char {
    c"it said no".as_ptr()
}
extern "C" fn vendor(_: Display) -> *const std::ffi::c_char {
    c"Stand-in".as_ptr()
}
extern "C" fn create_config(
    _: Display,
    _: c_int,
    entry: c_int,
    _: *mut c_void,
    _: c_int,
    id: *mut Id,
) -> Status {
    assert_eq!(entry, sys::ENTRYPOINT_ENCODE);
    // SAFETY: the caller's place for it.
    unsafe { *id = driver(|d| d.make("config")) };
    0
}
extern "C" fn config_attributes(_: Display, _: c_int, _: c_int, list: *mut ConfigAttrib, n: c_int) -> Status {
    // SAFETY: the caller's list, that long.
    for a in unsafe { std::slice::from_raw_parts_mut(list, n as usize) } {
        a.value = match a.kind {
            sys::CONFIG_RT_FORMAT => 0x1f,
            // As a chip has it whose bit rate needs firmware that isn't there.
            sys::CONFIG_RATE_CONTROL if driver(|d| d.without == "rate") => 0x10,
            sys::CONFIG_RATE_CONTROL => 0x16,
            sys::CONFIG_PACKED_HEADERS => 0x1f,
            _ => sys::CONFIG_NOT_SUPPORTED,
        };
    }
    driver(|d| d.answer("coding"))
}
extern "C" fn destroy_config(_: Display, id: Id) -> Status {
    driver(|d| d.destroy(id, "config"))
}
extern "C" fn create_surfaces(
    _: Display,
    _: u32,
    _: u32,
    _: u32,
    ids: *mut Id,
    n: u32,
    _: *mut SurfaceAttrib,
    _: u32,
) -> Status {
    // SAFETY: the caller's list, that long.
    for id in unsafe { std::slice::from_raw_parts_mut(ids, n as usize) } {
        *id = driver(|d| d.make("surface"));
    }
    0
}
extern "C" fn destroy_surfaces(_: Display, ids: *mut Id, n: c_int) -> Status {
    // SAFETY: the caller's list, that long.
    for &id in unsafe { std::slice::from_raw_parts(ids, n as usize) } {
        driver(|d| d.destroy(id, "surface"));
    }
    0
}
extern "C" fn export(_: Display, _: Id, _: u32, _: u32, _: *mut c_void) -> Status {
    1
}
extern "C" fn create_context(
    _: Display,
    _: Id,
    _: c_int,
    _: c_int,
    _: c_int,
    _: *mut Id,
    _: c_int,
    id: *mut Id,
) -> Status {
    // SAFETY: the caller's place for it.
    unsafe { *id = driver(|d| d.make("context")) };
    0
}
extern "C" fn destroy_context(_: Display, id: Id) -> Status {
    driver(|d| d.destroy(id, "context"))
}
extern "C" fn create_buffer(
    _: Display,
    _: Id,
    kind: c_int,
    size: u32,
    _: u32,
    data: *mut c_void,
    id: *mut Id,
) -> Status {
    let bytes = if data.is_null() {
        Vec::new()
    } else {
        // SAFETY: the caller's, that long.
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }.to_vec()
    };
    driver(|d| {
        let status = d.answer("memory");
        if status == 0 {
            // SAFETY: the caller's place for it.
            unsafe { *id = d.make("buffer") };
            d.buffers.insert(d.next, (kind, bytes));
        }
        status
    })
}
extern "C" fn destroy_buffer(_: Display, id: Id) -> Status {
    driver(|d| d.destroy(id, "buffer"))
}
extern "C" fn begin(_: Display, _: Id, _: Id) -> Status {
    0
}
extern "C" fn render(_: Display, _: Id, ids: *mut Id, n: c_int) -> Status {
    // SAFETY: the caller's list, that long.
    let ids = unsafe { std::slice::from_raw_parts(ids, n as usize) };
    driver(|d| {
        d.coded.clear();
        let mut kinds = Vec::new();
        for id in ids {
            let (kind, bytes) = d.buffers[id].clone();
            kinds.push(kind);
            match kind {
                e::PICTURE => {
                    let p: e::PictureParameters = read(&bytes);
                    let last = p.references[0];
                    let is = |p: Picture| (p.frame_idx, p.top_order);
                    if p.pic_fields & e::PIC_IDR == 0 {
                        assert_eq!(d.holds.get(&last.surface), Some(&is(last)), "the picture before");
                        assert_ne!(last.surface, p.current.surface, "written over what it refers to");
                    } else {
                        assert_eq!(last, Picture::NONE);
                    }
                    d.holds.insert(p.current.surface, is(p.current));
                }
                e::HEADER_DATA => d.coded.extend_from_slice(&bytes),
                _ => {}
            }
        }
        d.given.push(kinds);
    });
    0
}
extern "C" fn end(_: Display, _: Id) -> Status {
    driver(|d| d.answer("end"))
}
extern "C" fn sync(_: Display, _: Id, _: u64) -> Status {
    driver(|d| if d.without == "time" { sys::TIMED_OUT } else { 0 })
}
extern "C" fn map(_: Display, id: Id, to: *mut *mut c_void) -> Status {
    driver(|d| {
        let at: *mut c_void = if d.made[&id] == "image memory" {
            d.memory.as_mut_ptr().cast()
        } else {
            // In two pieces, as a driver may.
            let status = d.status;
            let piece = |b: &[u8]| e::Coded {
                size: b.len() as u32,
                bit_offset: 0,
                status,
                reserved1: 0,
                data: b.as_ptr(),
                next: std::ptr::null(),
                reserved: [0; 4],
            };
            let (a, b) = d.coded.split_at(5);
            d.segments = vec![piece(a), piece(b)];
            let start = d.segments.as_mut_ptr();
            // SAFETY: the two of them.
            unsafe { (*start).next = start.add(1).cast() };
            start.cast()
        };
        // SAFETY: the caller's place for it.
        unsafe { *to = at };
    });
    0
}
extern "C" fn unmap(_: Display, _: Id) -> Status {
    0
}
extern "C" fn create_image(
    _: Display,
    format: *mut e::ImageFormat,
    w: c_int,
    h: c_int,
    image: *mut e::Image,
) -> Status {
    let size = STRIDE * h as usize * 3 / 2;
    assert!(w as usize <= STRIDE);
    driver(|d| {
        d.memory = vec![0; size];
        let (id, buffer) = (d.make("image"), d.make("image memory"));
        // SAFETY: the caller's format, and its place for the image.
        unsafe {
            *image = e::Image {
                id,
                format: *format,
                buffer,
                width: w as u16,
                height: h as u16,
                data_size: size as u32,
                num_planes: 2,
                pitches: [STRIDE as u32, STRIDE as u32, 0],
                offsets: [0, (STRIDE * h as usize) as u32, 0],
                ..Default::default()
            }
        };
    });
    0
}
extern "C" fn destroy_image(_: Display, id: Id) -> Status {
    driver(|d| {
        d.destroy(id, "image");
        d.destroy(id + 1, "image memory")
    })
}
extern "C" fn put_image(
    _: Display,
    _: Id,
    _: Id,
    _: c_int,
    _: c_int,
    _: u32,
    _: u32,
    _: c_int,
    _: c_int,
    _: u32,
    _: u32,
) -> Status {
    driver(|d| d.put = d.memory.clone());
    0
}

static LIB: Lib = Lib {
    get_display,
    initialize,
    terminate,
    error: text,
    vendor,
    create_config,
    config_attributes,
    destroy_config,
    create_surfaces,
    destroy_surfaces,
    export,
    create_context,
    destroy_context,
    create_buffer,
    destroy_buffer,
    begin,
    render,
    end,
    map,
    unmap,
    create_image,
    destroy_image,
    put_image,
    sync,
};

const SIZE: (usize, usize) = (36, 20);

fn open(without: &'static str) -> Result<Encoder, String> {
    driver(|d| *d = Driver { without, ..Default::default() });
    let node = std::fs::File::open("/dev/null").unwrap();
    let shape = Shape { width: SIZE.0 as u32, height: SIZE.1 as u32, fps: 30, high: true };
    let settings = Settings { shape, bitrate: 8_000_000, keyframe_every: 4 };
    Encoder::with(Graphics::start(&LIB, node)?, settings)
}

fn grey(((luma, stride), (chroma, _)): Planes) -> Result<(), String> {
    for row in luma.chunks_mut(stride).take(SIZE.1) {
        row[..SIZE.0].fill(100);
    }
    for row in chroma.chunks_mut(stride).take(SIZE.1 / 2) {
        row[..SIZE.0].as_chunks_mut::<2>().0.fill([50, 60]);
    }
    Ok(())
}

fn nothing_left() {
    driver(|d| assert_eq!((d.made.len(), d.displays), (0, 0), "{:?}", d.made));
}

#[test]
fn each_picture_refers_to_the_last_and_keyframes_come_in_time_or_when_asked() {
    let mut enc = open("").unwrap();
    let mut keys = Vec::new();
    for i in 0..12 {
        let (data, key) = enc.encode(i == 6, grey).unwrap();
        keys.push(key);
        let shape = enc.settings.shape;
        let sets = headers::parameter_sets(&shape);
        assert_eq!(data.starts_with(&sets), key, "a keyframe can be started from");
        let kinds = driver(|d| d.given.last().unwrap().clone());
        assert_eq!(kinds.contains(&e::SEQUENCE), key);
        let end = [e::HEADER, e::HEADER_DATA, e::SLICE];
        assert!(kinds.ends_with(&end), "the slice's header, then the slice: {kinds:?}");
    }
    let at: Vec<usize> = (0..12).filter(|&i| keys[i]).collect();
    assert_eq!(at, [0, 4, 6, 10]);
    drop(enc);
    nothing_left();
}

#[test]
fn whats_past_the_edge_repeats_it() {
    let mut enc = open("").unwrap();
    enc.encode(false, grey).unwrap();
    driver(|d| {
        // 48 by 32 is coded: all of it is the picture's colour.
        let (luma, chroma) = d.put.split_at(STRIDE * 32);
        assert!(luma.chunks(STRIDE).all(|r| r[..48].iter().all(|&v| v == 100)));
        assert!(chroma.chunks(STRIDE).all(|r| r[..48].chunks(2).all(|c| c == [50, 60])));
    });
}

#[test]
fn graphics_that_cant_say_so_and_leave_nothing_behind() {
    for (without, says) in
        [("coding", "don't code H.264"), ("rate", "to a bit rate"), ("memory", "memory for")]
    {
        let e = open(without).err().unwrap();
        assert!(e.contains(says), "{e}");
        nothing_left();
    }
}

#[test]
fn after_a_failure_the_next_is_a_keyframe() {
    let mut enc = open("").unwrap();
    enc.encode(false, grey).unwrap();
    for without in ["end", "time"] {
        driver(|d| d.without = without);
        assert!(enc.encode(false, grey).is_err());
        driver(|d| d.without = "");
        assert!(enc.encode(false, grey).unwrap().1);
    }
    driver(|d| d.status = 0x200);
    assert!(enc.encode(false, grey).unwrap_err().contains("didn't finish"));
    driver(|d| d.status = 0);
    assert!(enc.encode(false, |_| Err("no picture".into())).is_err());
}
