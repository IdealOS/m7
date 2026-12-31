//! Whole streams from two encoders (tests/clips), against what ffmpeg makes of them,
//! then with pictures left out, cut short and damaged.

use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;

use h264::params::Order;
use h264::slice::{Kind, Marking};
use h264::{Error, Picture, Sequence};

const CLIPS: [&str; 6] = ["pyramid", "slices", "simple", "mixed", "ten", "apple"];

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/clips").join(name)
}

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(path(name).with_extension("h264")).unwrap()
}

/// `data`'s units, those of each picture together.
fn pictures(data: &[u8]) -> Vec<Vec<Range<usize>>> {
    let mut out: Vec<Vec<Range<usize>>> = vec![Vec::new()];
    let mut full = false;
    for unit in hevc::nal::in_stream(data) {
        let slice = matches!(data[unit.start] & 0x1f, 1 | 5);
        // A slice that starts at macroblock 0, whose first bit is then 1.
        let first = slice && data[unit.start + 1] & 0x80 != 0;
        if full && (first || !slice) {
            out.push(Vec::new());
            full = false;
        }
        full |= slice;
        out.last_mut().unwrap().push(unit);
    }
    out
}

/// Follow `data`: the pictures, and the order they're shown in.
fn follow(data: &[u8]) -> Result<(Vec<Picture>, Vec<u64>), Error> {
    let (mut s, mut decoded, mut shown) = (Sequence::new(), Vec::new(), Vec::new());
    for (i, units) in pictures(data).iter().enumerate() {
        let step = s.next(data, units, i as u64)?;
        decoded.extend(step.picture);
        shown.extend(step.show);
    }
    shown.extend(s.finish());
    Ok((decoded, shown))
}

/// What ffmpeg makes of clip `name`.
fn expected(name: &str, what: &str) -> Vec<Vec<i64>> {
    let text = std::fs::read_to_string(path(name).with_extension(what)).unwrap();
    text.lines().map(|l| l.split(' ').map(|n| n.parse().unwrap()).collect()).collect()
}

#[test]
fn pictures_are_shown_in_ffmpegs_order() {
    for name in CLIPS {
        let expected: Vec<u64> = expected(name, "frames").iter().map(|l| l[0] as u64).collect();
        let (pictures, shown) = follow(&clip(name)).unwrap();
        assert_eq!(shown, expected, "{name}");
        assert_eq!(pictures.len(), expected.len(), "{name}");
    }
}

#[test]
fn slice_headers_are_as_ffmpeg_reads_them() {
    for name in CLIPS {
        let (pictures, _) = follow(&clip(name)).unwrap();
        let slices: Vec<Vec<i64>> = pictures
            .iter()
            .flat_map(|p| &p.slices)
            .map(|s| {
                let h = &s.header;
                let kind = match h.kind {
                    Kind::P => 0,
                    Kind::B => 1,
                    Kind::I => 2,
                };
                vec![kind, h.first.into(), h.frame_num.into(), h.qp_delta.into(), h.data.into()]
            })
            .collect();
        assert_eq!(slices, expected(name, "slices"), "{name}");
    }
}

#[test]
fn every_reference_is_there_and_nothing_needed_is_let_go() {
    for name in CLIPS {
        let data = clip(name);
        let (mut s, mut there) = (Sequence::new(), HashSet::new());
        for (i, units) in pictures(&data).iter().enumerate() {
            let i = i as u64;
            let p = s.next(&data, units, i).unwrap().picture.unwrap();
            assert_eq!(p.missing, 0, "{name} {i}");
            assert!(p.kept.len() <= p.sps.max_refs.into(), "{name} {i}");
            assert!(p.kept.iter().all(|r| there.contains(&r.id)), "{name} {i}: {:?}", p.kept);
            for s in &p.slices {
                assert_eq!(s.lists[0].len(), s.header.refs[0].into(), "{name} {i}");
                assert_eq!(s.lists[1].len(), s.header.refs[1].into(), "{name} {i}");
                if s.header.kind == Kind::B {
                    // The encoders' own order: first in each list is one from its side.
                    let order = |l: usize| p.kept[usize::from(s.lists[l][0])].order[0];
                    assert!(order(0) < p.order[0] && order(1) > p.order[0], "{name} {i}");
                }
            }
            there.insert(i);
            there.retain(|&id| s.needs(id));
        }
    }
}

#[test]
fn the_clips_have_what_they_are_for() {
    let all = |name| follow(&clip(name)).unwrap().0;
    let slices = |p: &[Picture], f: &dyn Fn(&h264::Slice) -> bool| p.iter().flat_map(|p| &p.slices).any(f);

    let p = all("pyramid");
    assert!(slices(&p, &|s| s.header.weights.is_some()), "weights");
    assert!(slices(&p, &|s| !s.header.moves[0].is_empty()), "lists reordered");
    let forgets =
        |s: &h264::Slice| s.header.marking.iter().flatten().any(|m| matches!(m, Marking::ForgetShort(_)));
    assert!(slices(&p, &forgets), "references forgotten by command");
    assert_eq!(p.iter().filter(|p| p.idr).count(), 1, "starts that aren't IDR pictures");

    let p = all("slices");
    assert!(p.iter().all(|p| p.slices.len() == 4 && p.pps.weighted_b == 2));
    assert!(slices(&p, &|s| s.header.kind == Kind::B && !s.header.direct_spatial));

    let p = all("simple");
    assert!(p.iter().all(|p| p.sps.order == Order::Decoding && !p.pps.cabac && !p.pps.transform_8x8));

    let p = all("mixed");
    assert!(p.iter().all(|p| p.sps.mbaff));
    assert!(p.iter().any(|p| p.kept.len() > 8));
    assert!(p.iter().all(|p| p.order[1] == p.order[0] - 1), "the bottom field first");

    let p = all("ten");
    assert!(p.windows(2).any(|w| w[1].reference && w[1].frame_num < w[0].frame_num), "numbers wrap");
}

#[test]
fn the_parameters_are_the_encoders() {
    let first = |name| follow(&clip(name)).unwrap().0.remove(0);
    let (p, t, s, o) = (first("pyramid"), first("ten"), first("slices"), first("simple"));
    assert_eq!((p.sps.visible(), p.sps.profile, p.sps.depth_luma), ((0, 0, 176, 144), 100, 8));
    assert_eq!((p.sps.max_refs, p.sps.max_reorder()), (5, 2));
    assert_eq!((t.sps.profile, t.sps.chroma_format, t.sps.depth_luma, t.sps.depth_chroma), (122, 2, 10, 10));
    let c = s.sps.vui.colour;
    assert_eq!((c.primaries, c.transfer, c.matrix, c.full_range), (1, 1, 1, true));
    // Coded in whole blocks, and cropped.
    assert_eq!((o.sps.width, o.sps.height, o.sps.visible()), (9, 7, (0, 0, 130, 98)));
    // The last lines of an interlaced picture's blocks.
    assert_eq!(first("mixed").sps.height, 8);

    // None of its own; the standard's; and those given, by rows.
    assert_eq!(p.pps.scaling(&p.sps).small, [[16; 16]; 6]);
    let jvt = s.pps.scaling(&s.sps);
    assert_eq!((jvt.small[0][..5].to_vec(), jvt.small[3][15]), (vec![6, 13, 20, 28, 13], 34));
    assert_eq!((jvt.large[0][..4].to_vec(), jvt.large[1][63]), (vec![6, 10, 13, 16], 35));
    let own = t.pps.scaling(&t.sps);
    let given = [6, 13, 20, 28, 14, 21, 29, 32, 22, 30, 33, 37, 31, 34, 38, 42];
    assert_eq!(own.small, [given, given, given, [16; 16], [16; 16], [16; 16]]);
    assert_eq!(own.large[1].to_vec(), (9..73).collect::<Vec<u8>>());
    assert_eq!(own.large[0], [16; 64]);
}

#[test]
fn starting_partway_skips_what_it_cant_decode() {
    let data = clip("pyramid");
    let pictures = pictures(&data);
    let mut s = Sequence::new();
    s.next(&data, &pictures[0], 0).unwrap();
    s.restart();
    // Nothing until a picture that refers to no other, then not those that lead up to it.
    let (mut got, mut shown) = (Vec::new(), Vec::new());
    for (i, units) in pictures.iter().enumerate().skip(3) {
        let step = s.next(&data, units, i as u64).unwrap();
        got.extend(step.picture.map(|p| (p.id, p.slices[0].header.kind, p.order[0])));
        shown.extend(step.show);
    }
    shown.extend(s.finish());
    let (first, kind, order) = got[0];
    assert!(first > 3 && kind == Kind::I);
    assert!(got[1..].iter().all(|g| g.2 > order), "{got:?}");
    assert!(got.len() < pictures.len() - first as usize, "none was skipped");
    // What's left is shown in the same order as ever.
    let whole = follow(&data).unwrap().1;
    let ids: HashSet<u64> = got.iter().map(|g| g.0).collect();
    assert_eq!(shown, whole.into_iter().filter(|id| ids.contains(id)).collect::<Vec<_>>());
}

/// Lose each picture in turn, but for those the order is counted from: the rest are still
/// shown, once each and in order, and what's missing is made up for.
#[test]
fn a_lost_picture_costs_only_what_refers_to_it() {
    for name in CLIPS {
        let data = clip(name);
        let pictures = pictures(&data);
        let (decoded, whole) = follow(&data).unwrap();
        for lost in (0..pictures.len()).filter(|&i| !decoded[i].idr) {
            let (mut s, mut shown, mut missing) = (Sequence::new(), Vec::new(), 0);
            for (i, units) in pictures.iter().enumerate().filter(|(i, _)| *i != lost) {
                let step = s.next(&data, units, i as u64).unwrap();
                missing += step.picture.map_or(0, |p| p.missing);
                shown.extend(step.show);
            }
            shown.extend(s.finish());
            let rest: Vec<u64> = whole.iter().copied().filter(|&i| i != lost as u64).collect();
            assert_eq!(shown, rest, "{name} without {lost}");
            if name == "simple" && lost + 1 < pictures.len() {
                assert_eq!(missing, 1, "each refers to the one before: {lost}");
            }
        }
    }
}

/// Cutting a clip short, or damaging it, gives an answer or an error.
#[test]
fn damaged_streams_are_errors_not_panics() {
    let mut seed = 1u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for name in CLIPS {
        let whole = clip(name);
        let pictures = pictures(&whole);
        for cut in (0..whole.len().min(3000)).step_by(5) {
            let mut s = Sequence::new();
            for (i, units) in pictures.iter().enumerate() {
                let _ = s.next(&whole[..cut], units, i as u64);
            }
        }
        // The headers are at the start of each unit: aim there, and carry on after
        // each error as a player would.
        for _ in 0..400 {
            let mut data = whole.clone();
            for _ in 0..1 + random() % 4 {
                // The parameter sets, which come first, as often as the rest.
                let units = &pictures[if random() & 1 == 0 { 0 } else { random() as usize % pictures.len() }];
                let unit = &units[random() as usize % units.len()];
                let at = unit.start + random() as usize % unit.len().min(40);
                data[at] = if random() & 1 == 0 { random() as u8 } else { data[at] ^ (1 << (random() % 8)) };
            }
            let (mut s, mut shown) = (Sequence::new(), HashSet::new());
            for (i, units) in pictures.iter().enumerate() {
                let Ok(step) = s.next(&data, units, i as u64) else { continue };
                if let Some(p) = &step.picture {
                    assert!(p.kept.len() <= 16);
                    let _ = (p.pps.scaling(&p.sps), p.sps.visible());
                    for s in &p.slices {
                        assert!(s.lists.iter().flatten().all(|&i| usize::from(i) < p.kept.len()));
                        assert!([0, 1].iter().all(|&l| s.lists[l].len() == s.header.refs[l].into()));
                        assert!(s.header.data as usize <= 8 * s.unit.len());
                    }
                }
                for id in step.show {
                    assert!(shown.insert(id), "{name}: {id} shown twice");
                }
            }
        }
    }
}
