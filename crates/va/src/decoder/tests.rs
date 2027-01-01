//! Whole streams through a stand-in for libva and its driver, which has no pixels but
//! keeps track of which picture is in which surface.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::os::fd::IntoRawFd;

use super::*;
use crate::sys::{
    ConfigAttrib, Display, Exported, Lib, PictureParameters, SliceParameters, Status, SurfaceAttrib, encode,
};

/// A picture as its slices' parameters name it: its orders, and which start it's after
/// (orders count from 0 again there).
type Name = (i32, i32);

struct Queued {
    surface: Id,
    name: Name,
    refs: Vec<(Id, Name)>,
}

#[derive(Default)]
struct Driver {
    next: Id,
    surfaces: Vec<Id>,
    buffers: HashMap<Id, (c_int, Vec<u8>)>,
    /// What each surface holds, once it's done.
    holds: HashMap<Id, Name>,
    /// Begun and not ended, and the parameters given.
    begun: Option<(Id, Vec<Id>)>,
    queue: VecDeque<Queued>,
    /// How many times to say it isn't done, for each picture; and how many it has.
    slow: u32,
    asked: u32,
    done: u32,
    /// The picture to fail on, counted as they're done.
    fails: Option<u32>,
    /// What it refuses to do.
    refuses: &'static str,
    modifier: u64,
    /// What it was last set up to decode.
    profile: c_int,
    /// What its surfaces are made of.
    fourcc: u32,
    /// Surfaces the caller is showing.
    shown: Vec<Id>,
    wrong: Vec<String>,
    /// Displays, configs, contexts and sets of surfaces there are.
    open: i32,
}

thread_local! {
    static DRIVER: RefCell<Driver> = RefCell::default();
}

fn driver<T>(f: impl FnOnce(&mut Driver) -> T) -> T {
    DRIVER.with(|d| f(&mut d.borrow_mut()))
}

impl Driver {
    fn id(&mut self) -> Id {
        self.next += 1;
        self.next
    }

    fn answer(&self, what: &str) -> Status {
        if self.refuses == what { 1 } else { 0 }
    }

    /// Do the oldest picture queued.
    fn step(&mut self) -> Status {
        let Some(Queued { surface, name, refs }) = self.queue.pop_front() else { return 0 };
        for (at, wanted) in refs {
            if self.holds.get(&at) != Some(&wanted) {
                let has = self.holds.get(&at);
                self.wrong.push(format!("{name:?} refers to {wanted:?} in {at}, which has {has:?}"));
            }
        }
        if self.shown.contains(&surface) {
            self.wrong.push(format!("{name:?} written over a picture that's shown"));
        }
        self.holds.insert(surface, name);
        self.done += 1;
        self.asked = 0;
        if self.fails == Some(self.done) { 0x17 } else { 0 }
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
    driver(|d| {
        d.open += 1;
        d.answer("initialize")
    })
}
extern "C" fn terminate(_: Display) -> Status {
    driver(|d| d.open -= 1);
    0
}
extern "C" fn error(_: Status) -> *const std::ffi::c_char {
    c"it said no".as_ptr()
}
extern "C" fn vendor(_: Display) -> *const std::ffi::c_char {
    c"Stand-in".as_ptr()
}
extern "C" fn create_config(
    _: Display,
    profile: c_int,
    _: c_int,
    _: *mut c_void,
    _: c_int,
    id: *mut Id,
) -> Status {
    driver(|d| {
        d.profile = profile;
        let s = d.answer("config");
        if s == 0 {
            d.open += 1;
            // SAFETY: the caller's place for it.
            unsafe { *id = d.id() };
        }
        s
    })
}
/// As Intel's driver for a chip that decodes H.264 and H.265 in 8 bits up to 8192 wide.
extern "C" fn config_attributes(
    _: Display,
    profile: c_int,
    _: c_int,
    list: *mut ConfigAttrib,
    count: c_int,
) -> Status {
    if driver(|d| d.refuses == "config") || profile == sys::PROFILE_HEVC_MAIN10 {
        return 0xc;
    }
    // SAFETY: the caller's list, as long as it says.
    for a in unsafe { std::slice::from_raw_parts_mut(list, count as usize) } {
        a.value = match a.kind {
            sys::CONFIG_RT_FORMAT => sys::RT_FORMAT_YUV420,
            sys::CONFIG_MAX_WIDTH => 8192,
            sys::CONFIG_MAX_HEIGHT if profile == sys::PROFILE_H264_HIGH => 2304,
            _ => sys::CONFIG_NOT_SUPPORTED,
        };
    }
    0
}
extern "C" fn destroy(_: Display, _: Id) -> Status {
    driver(|d| d.open -= 1);
    0
}
extern "C" fn create_surfaces(
    _: Display,
    sampling: u32,
    _: u32,
    _: u32,
    out: *mut Id,
    count: u32,
    attrib: *mut SurfaceAttrib,
    attribs: u32,
) -> Status {
    // SAFETY: as many as it says.
    let (out, attrib) = unsafe { (std::slice::from_raw_parts_mut(out, count as usize), &*attrib) };
    assert_eq!((attribs, attrib.kind), (1, 1));
    driver(|d| {
        // NV12, or P010 for H.265's Main 10.
        let ten = d.profile == 18;
        let pixels = if ten { (0x100, 0x3031_3050) } else { (1, 0x3231_564e) };
        assert_eq!((sampling, attrib.value), pixels);
        d.fourcc = pixels.1 as u32;
        let s = d.answer("surfaces");
        if s == 0 {
            d.open += 1;
            out.fill_with(|| d.id());
            d.surfaces = out.to_vec();
        }
        s
    })
}
extern "C" fn destroy_surfaces(_: Display, _: *mut Id, _: c_int) -> Status {
    driver(|d| {
        if !d.queue.is_empty() {
            d.wrong.push("closed with pictures still to do".into());
        }
        d.open -= 1;
    });
    0
}
extern "C" fn export(_: Display, _: Id, kind: u32, _: u32, out: *mut c_void) -> Status {
    assert_eq!(kind, sys::MEMORY_DRM_PRIME_2);
    // SAFETY: the structure that kind is described by.
    let out = unsafe { &mut *out.cast::<Exported>() };
    let fd = File::open("/dev/null").unwrap().into_raw_fd();
    out.fourcc = driver(|d| d.fourcc);
    (out.num_objects, out.num_layers) = (1, 1);
    out.objects[0] = sys::Object { fd, size: 0, modifier: driver(|d| d.modifier) };
    out.layers[0].num_planes = 2;
    out.layers[0].offset[1] = 256 * 192;
    out.layers[0].pitch = [256, 256, 0, 0];
    0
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
    driver(|d| unsafe {
        d.open += 1;
        *id = d.id();
    });
    0
}
extern "C" fn create_buffer(
    _: Display,
    _: Id,
    kind: c_int,
    size: u32,
    count: u32,
    data: *mut c_void,
    id: *mut Id,
) -> Status {
    // SAFETY: that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), (size * count) as usize) }.to_vec();
    driver(|d| {
        let new = d.id();
        d.buffers.insert(new, (kind, bytes));
        // SAFETY: the caller's place for it.
        unsafe { *id = new };
    });
    0
}
extern "C" fn destroy_buffer(_: Display, id: Id) -> Status {
    driver(|d| d.buffers.remove(&id));
    0
}
extern "C" fn begin(_: Display, _: Id, into: Id) -> Status {
    driver(|d| {
        if d.begun.replace((into, Vec::new())).is_some() {
            d.wrong.push("a picture begun inside another".into());
        }
    });
    0
}
extern "C" fn render(_: Display, _: Id, ids: *mut Id, count: c_int) -> Status {
    // SAFETY: as many as it says.
    let ids = unsafe { std::slice::from_raw_parts(ids, count as usize) };
    driver(|d| {
        d.begun.as_mut().unwrap().1.extend(ids);
        d.answer("render")
    })
}
extern "C" fn end(_: Display, _: Id) -> Status {
    driver(|d| {
        let (into, ids) = d.begun.take().unwrap();
        if d.refuses == "render" {
            return 0;
        }
        let given: Vec<(c_int, Vec<u8>)> = ids.iter().map(|id| d.buffers[id].clone()).collect();
        let (name, refs) = if matches!(d.profile, 17 | 18) { h265(into, &given) } else { h264(into, &given) };
        d.queue.push_back(Queued { surface: into, name, refs });
        0
    })
}

/// A picture's name, and the surfaces it needs with what should be in them, from what the
/// driver was given: checked for sense on the way.
fn h264(into: Id, given: &[(c_int, Vec<u8>)]) -> (Name, Vec<(Id, Name)>) {
    let p: PictureParameters = read(&given[0].1);
    assert_eq!((given[0].0, given[1].0), (sys::PICTURE_PARAMETERS, sys::SCALING_LISTS));
    assert_eq!(p.current.surface, into);
    let there = p.references.iter().take_while(|r| r.flags & sys::PICTURE_INVALID == 0);
    let refs: Vec<_> = there.map(|r| (r.surface, (r.top_order, r.bottom_order))).collect();
    for (parameters, unit) in slices(&given[2..]) {
        let s: SliceParameters = read(parameters);
        assert_eq!(s.data_size as usize, unit.len());
        assert!(matches!(unit[0] & 0x1f, 1 | 5), "from its unit's header on");
        for r in s.lists.iter().flatten().filter(|r| r.flags & sys::PICTURE_INVALID == 0) {
            assert!(refs.contains(&(r.surface, (r.top_order, r.bottom_order))));
        }
    }
    ((p.current.top_order, p.current.bottom_order), refs)
}

fn h265(into: Id, given: &[(c_int, Vec<u8>)]) -> (Name, Vec<(Id, Name)>) {
    let p: sys::hevc::PictureParameters = read(&given[0].1);
    assert_eq!(given[0].0, sys::PICTURE_PARAMETERS);
    assert_eq!(p.current.surface, into);
    let there = p.references.iter().take_while(|r| r.flags & sys::hevc::PICTURE_INVALID == 0);
    let refs: Vec<_> = there.map(|r| (r.surface, (r.order, r.order))).collect();
    // Scaling lists are there exactly when the picture says it uses them.
    let lists = (p.pic_fields >> 4 & 1) as usize;
    assert_eq!(given.iter().filter(|g| g.0 == sys::SCALING_LISTS).count(), lists);
    for (parameters, unit) in slices(&given[1 + lists..]) {
        let s: sys::hevc::SliceParameters = read(parameters);
        assert_eq!(s.data_size as usize, unit.len());
        assert!(unit[0] >> 1 <= 21, "from its unit's header on");
        assert!(s.lists.iter().flatten().all(|&at| at == 0xff || usize::from(at) < refs.len()));
    }
    ((p.current.order, p.current.order), refs)
}

/// Slices' parameters, each with its unit right after it.
fn slices(given: &[(c_int, Vec<u8>)]) -> Vec<(&[u8], &[u8])> {
    assert!(!given.is_empty() && given.len().is_multiple_of(2));
    let pairs = given.chunks(2).map(|c| {
        assert_eq!((c[0].0, c[1].0), (sys::SLICE_PARAMETERS, sys::SLICE_DATA));
        (c[0].1.as_slice(), c[1].1.as_slice())
    });
    pairs.collect()
}

extern "C" fn sync(_: Display, surface: Id, limit: u64) -> Status {
    driver(|d| {
        if !d.queue.iter().any(|q| q.surface == surface) {
            return 0;
        }
        d.asked += 1;
        if limit == 0 && d.asked <= d.slow {
            return sys::TIMED_OUT;
        }
        // Everything before it is done first.
        while d.queue[0].surface != surface {
            d.step();
        }
        d.step()
    })
}

// Coding's, which decoding never calls.
extern "C" fn map(_: Display, _: Id, _: *mut *mut c_void) -> Status {
    1
}
extern "C" fn no_buffer(_: Display, _: Id) -> Status {
    1
}
extern "C" fn create_image(
    _: Display,
    _: *mut encode::ImageFormat,
    _: c_int,
    _: c_int,
    _: *mut encode::Image,
) -> Status {
    1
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
    1
}

static LIB: Lib = Lib {
    get_display,
    initialize,
    terminate,
    error,
    vendor,
    create_config,
    config_attributes,
    destroy_config: destroy,
    create_surfaces,
    destroy_surfaces,
    export,
    create_context,
    destroy_context: destroy,
    create_buffer,
    destroy_buffer,
    begin,
    render,
    end,
    map,
    unmap: no_buffer,
    create_image,
    destroy_image: no_buffer,
    put_image,
    sync,
};

fn clip(name: &str) -> (Vec<u8>, Vec<Vec<Range<usize>>>, Vec<u64>) {
    let path = format!("{}/../h264/tests/clips/{name}", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(format!("{path}.h264")).unwrap();
    let frames = std::fs::read_to_string(format!("{path}.frames")).unwrap();
    let mut units: Vec<Vec<Range<usize>>> = vec![Vec::new()];
    let mut full = false;
    for unit in hevc::nal::in_stream(&data) {
        let slice = matches!(data[unit.start] & 0x1f, 1 | 5);
        if full && (!slice || data[unit.start + 1] & 0x80 != 0) {
            units.push(Vec::new());
            full = false;
        }
        full |= slice;
        units.last_mut().unwrap().push(unit);
    }
    (data, units, frames.lines().map(|l| l.parse().unwrap()).collect())
}

fn clip265(name: &str) -> (Vec<u8>, Vec<Vec<Range<usize>>>, Vec<u64>) {
    let path = format!("{}/../hevc/tests/clips/{name}", env!("CARGO_MANIFEST_DIR"));
    let data = std::fs::read(format!("{path}.h265")).unwrap();
    let frames = std::fs::read_to_string(format!("{path}.frames")).unwrap();
    let units = hevc::nal::pictures(&data);
    (data, units, frames.lines().map(|l| l.parse().unwrap()).collect())
}

fn open_as<C: Codec>(data: &[u8], units: &[Range<usize>]) -> Result<Decoder<C>, String> {
    let mut stream = C::new();
    for u in units {
        stream.parameters(&data[u.clone()]).unwrap();
    }
    let shape = Decoder::check(&stream)?;
    Decoder::with(Graphics::start(&LIB, File::open("/dev/null").unwrap())?, stream, shape)
}

fn open(data: &[u8], units: &[Range<usize>]) -> Result<Decoder<h264::Sequence>, String> {
    open_as(data, units)
}

/// Feed `units` from the first on, holding the last `held` pictures as a display does:
/// the stamps of those shown, which are where each is in `units`.
fn play<C: Codec>(d: &mut Decoder<C>, data: &[u8], units: &[Vec<Range<usize>>], held: usize) -> Vec<u64> {
    let (mut shown, mut fed) = (Vec::new(), 0);
    let mut holding: VecDeque<u32> = VecDeque::new();
    for _ in 0..units.len() * 20 {
        while fed < units.len() && d.feed(data, &units[fed], fed as u64).unwrap() {
            fed += 1;
        }
        if fed == units.len() {
            d.stop();
        }
        while let Some(f) = d.frame() {
            shown.push(f.stamp);
            holding.push_back(f.index);
            driver(|s| s.shown.push(s.surfaces[f.index as usize]));
            if holding.len() > held {
                let index = holding.pop_front().unwrap();
                driver(|s| s.shown.remove(0));
                d.requeue(index);
            }
        }
        if d.finished() {
            break;
        }
    }
    assert!(d.finished(), "stuck after {fed} of {}, {} shown", units.len(), shown.len());
    for index in holding {
        driver(|s| s.shown.remove(0));
        d.requeue(index);
    }
    shown
}

fn nothing_wrong() {
    driver(|d| {
        assert_eq!(d.wrong, Vec::<String>::new());
        assert_eq!((d.open, d.buffers.len()), (0, 0), "all let go of");
        *d = Driver::default();
    });
}

const CLIPS: [&str; 5] = ["pyramid", "slices", "simple", "mixed", "apple"];

fn whole<C: Codec>(name: &str, (data, units, expected): (Vec<u8>, Vec<Vec<Range<usize>>>, Vec<u64>)) {
    for (spare, held, slow) in [(1, 1, 0), (2, 2, 3), (4, 3, 1)] {
        driver(|d| (d.slow, d.modifier) = (slow, Y_TILED));
        let mut d = open_as::<C>(&data, &units[0]).unwrap();
        let (layout, fds) = d.start(d.min_buffers() + spare).unwrap();
        assert_eq!(fds.len() as u32, d.min_buffers() + spare);
        assert_eq!((layout.stride, layout.chroma_offset, layout.tiled), (256, 256 * 192, true));
        assert_eq!(layout.ten, name == "ten-slices");
        assert_eq!(play(&mut d, &data, &units, held), expected, "{name}, {spare} spare");
        assert_eq!((d.errors, d.patched), (0, 0), "{name}: {:?}", d.last_error);
        drop(d);
        nothing_wrong();
    }
}

#[test]
fn whole_clips_come_out_in_order_with_no_reference_written_over() {
    for name in CLIPS {
        whole::<h264::Sequence>(name, clip(name));
    }
    for name in ["pyramid", "layers", "odd", "apple", "ten-slices"] {
        whole::<hevc::Sequence>(name, clip265(name));
    }
}

#[test]
fn an_h265_seek_starts_afresh() {
    let (data, units, expected) = clip265("pyramid");
    // A random access point with pictures after it that are shown before it, and refer to
    // ones before it: those are left out.
    let start = units.iter().rposition(|u| u.iter().any(|u| data[u.start] >> 1 == hevc::nal::CRA)).unwrap();
    assert!(start > 10, "{start}");
    let mut d = open_as::<hevc::Sequence>(&data, &units[0]).unwrap();
    d.start(d.min_buffers() + 4).unwrap();
    for (i, u) in units[..3].iter().enumerate() {
        assert!(d.feed(&data, u, i as u64).unwrap());
    }
    d.seek();
    let shown = play(&mut d, &data, &units[start..], 1);
    let at = expected.iter().position(|&n| n == start as u64).unwrap();
    assert_eq!(shown, expected[at..].iter().map(|n| n - start as u64).collect::<Vec<_>>());
    assert_eq!(d.errors, 0);
    drop(d);
    nothing_wrong();
}

#[test]
fn a_seek_starts_afresh_and_leaves_what_is_shown() {
    let (data, units, expected) = clip("pyramid");
    // It can start at any picture with a slice of kind 2, which refers to no other.
    let slices = include_str!("../../../h264/tests/clips/pyramid.slices");
    let start = slices.lines().enumerate().filter(|(_, l)| l.starts_with("2 ")).last().unwrap().0;
    assert!(start > 20, "{start}");
    let mut d = open(&data, &units[0]).unwrap();
    driver(|d| d.slow = 2);
    d.start(d.min_buffers() + 4).unwrap();
    let mut fed = 0;
    let first = loop {
        while d.feed(&data, &units[fed], fed as u64).unwrap() {
            fed += 1;
        }
        if let Some(f) = d.frame() {
            break f;
        }
    };
    driver(|s| s.shown.push(s.surfaces[first.index as usize]));
    d.seek();
    let shown = play(&mut d, &data, &units[start..], 1);
    // Pictures after it that are shown before it may need earlier ones, and are left out.
    let at = expected.iter().position(|&n| n == start as u64).unwrap();
    assert_eq!(shown, expected[at..].iter().map(|n| n - start as u64).collect::<Vec<_>>());
    drop(d);
    nothing_wrong();
}

#[test]
fn a_picture_the_graphics_fail_on_is_passed_over() {
    let (data, units, mut expected) = clip("simple");
    driver(|d| d.fails = Some(5));
    let mut d = open(&data, &units[0]).unwrap();
    d.start(d.min_buffers() + 2).unwrap();
    expected.remove(4);
    assert_eq!(play(&mut d, &data, &units, 1), expected);
    assert_eq!(d.errors, 1);
    assert!(d.last_error.as_deref().unwrap().contains("it said no (0x17)"), "{:?}", d.last_error);
    drop(d);
    nothing_wrong();
}

#[test]
fn a_picture_missing_or_refused_doesnt_stop_the_rest() {
    for name in CLIPS {
        let (data, mut units, _) = clip(name);
        let count = units.len();
        units.remove(7);
        let mut d = open(&data, &units[0]).unwrap();
        d.start(d.min_buffers() + 2).unwrap();
        assert_eq!(play(&mut d, &data, &units, 1).len(), count - 1, "{name}");
        drop(d);
        nothing_wrong();

        // Every picture refused: none shown, and it still ends.
        driver(|d| d.refuses = "render");
        let mut d = open(&data, &units[0]).unwrap();
        d.start(d.min_buffers() + 2).unwrap();
        assert_eq!(play(&mut d, &data, &units, 1), [0; 0], "{name}");
        assert_eq!(d.errors as usize, count - 1);
        drop(d);
        nothing_wrong();
    }
}

#[test]
fn what_it_cant_do_is_an_error_that_says_why() {
    let (data, units, _) = clip("ten");
    let e = open(&data, &units[0]).err().unwrap();
    assert!(e.contains("4:2:0"), "{e}");
    driver(|d| d.refuses = "config");
    let (data, units, _) = clip265("odd");
    let e = open_as::<hevc::Sequence>(&data, &units[0]).err().unwrap();
    assert!(e.contains("don't decode H.265"), "{e}");
    nothing_wrong();
    let (data, units, _) = clip("simple");
    for (refuses, says) in [("initialize", "no driver"), ("config", "don't decode H.264")] {
        driver(|d| d.refuses = refuses);
        let e = open(&data, &units[0]).err().unwrap();
        assert!(e.contains(says), "{e}");
        nothing_wrong();
    }
    driver(|d| d.refuses = "surfaces");
    let mut d = open(&data, &units[0]).unwrap();
    assert!(d.start(4).unwrap_err().contains("buffers for its pictures"));
    drop(d);
    nothing_wrong();
    // Another tiling, which nothing here can read.
    driver(|d| d.modifier = Y_TILED + 2);
    let mut d = open(&data, &units[0]).unwrap();
    assert!(d.start(4).unwrap_err().contains("modifier 0x100000000000004"));
    drop(d);
    nothing_wrong();
}

#[test]
fn it_says_the_largest_pictures_the_graphics_decode() {
    let ask = || all_largest(&Graphics::start(&LIB, File::open("/dev/null").unwrap()).unwrap());
    // No more than is asked of them, and no limit where the driver names none.
    assert_eq!(ask(), Largest { h264: Some((4096, 2304)), hevc: Some((4096, 4096)), hevc_ten: None });
    driver(|d| d.refuses = "config");
    assert_eq!(ask(), Largest::default());
    assert_eq!(driver(|d| d.open), 0, "all let go of");
}
