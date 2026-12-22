//! Whole streams from two encoders (tests/clips), against what ffmpeg makes of them,
//! then cut short and damaged.

use std::collections::HashSet;
use std::path::PathBuf;

use hevc::slice::Kind;
use hevc::{Error, Picture, Sequence, nal};

const CLIPS: [&str; 5] = ["pyramid", "ten-slices", "layers", "odd", "apple"];

fn clip(name: &str) -> Vec<u8> {
    std::fs::read(path(name).with_extension("h265")).unwrap()
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/clips").join(name)
}

/// Follow `data`: the pictures, and the order they're shown in.
fn follow(data: &[u8]) -> Result<(Vec<Picture>, Vec<u64>), Error> {
    let (mut s, mut pictures, mut shown) = (Sequence::new(), Vec::new(), Vec::new());
    for (i, units) in nal::pictures(data).iter().enumerate() {
        let step = s.next(data, units, i as u64)?;
        pictures.extend(step.picture);
        shown.extend(step.show);
    }
    shown.extend(s.finish());
    Ok((pictures, shown))
}

#[test]
fn pictures_are_shown_in_ffmpegs_order() {
    for name in CLIPS {
        let frames = std::fs::read_to_string(path(name).with_extension("frames")).unwrap();
        let expected: Vec<u64> = frames.lines().map(|l| l.parse().unwrap()).collect();
        let (pictures, shown) = follow(&clip(name)).unwrap();
        assert_eq!(shown, expected, "{name}");
        assert_eq!(pictures.len(), expected.len(), "{name}");
    }
}

#[test]
fn every_reference_is_there_and_on_its_side() {
    for name in CLIPS {
        let (pictures, _) = follow(&clip(name)).unwrap();
        for p in &pictures {
            assert_eq!(p.missing, 0, "{name} {}", p.id);
            let order = |i: &u8| p.kept[usize::from(*i)].order;
            assert!(p.before.iter().all(|i| order(i) < p.order), "{name} {}", p.id);
            assert!(p.after.iter().all(|i| order(i) > p.order), "{name} {}", p.id);
            assert!(p.kept.len() < p.sps.max_kept.into(), "{name} {}", p.id);
            for s in &p.slices {
                assert_eq!(s.lists[0].len(), s.header.refs[0].into(), "{name}");
                assert_eq!(s.lists[1].len(), s.header.refs[1].into(), "{name}");
                assert_eq!(s.header.kind == Kind::I, s.lists[0].is_empty(), "{name}");
            }
        }
    }
}

#[test]
fn the_parameters_are_the_encoders() {
    let sps = |name| follow(&clip(name)).unwrap().0[0].sps.clone();
    let (p, t, o) = (sps("pyramid"), sps("ten-slices"), sps("odd"));
    assert_eq!((p.visible(), p.profile, p.depth_luma, p.log2_ctb()), ((0, 0, 176, 144), 1, 8, 6));
    assert_eq!((t.visible(), t.profile, t.depth_luma, t.log2_ctb()), ((0, 0, 192, 112), 2, 10, 5));
    assert_eq!(
        (t.colour.primaries, t.colour.transfer, t.colour.matrix, t.colour.full_range),
        (1, 1, 1, false)
    );
    assert_eq!(t.scaling, Some(Default::default()));
    assert_eq!(t.timing, Some((24, 1)));
    // Coded in whole blocks, and cropped.
    assert_eq!((o.width, o.height, o.visible()), (136, 104, (0, 0, 130, 98)));
    let (pictures, _) = follow(&clip("ten-slices")).unwrap();
    assert!(pictures.iter().all(|p| p.slices.len() == 2 && p.pps.wavefront));
}

#[test]
fn starting_partway_skips_what_it_cant_decode() {
    let data = clip("pyramid");
    let pictures = nal::pictures(&data);
    let mut s = Sequence::new();
    s.next(&data, &pictures[0], 0).unwrap();
    s.restart();
    // Nothing until a random access point, then not the pictures that lead up to it.
    let mut got = Vec::new();
    for (i, units) in pictures.iter().enumerate().skip(3) {
        let step = s.next(&data, units, i as u64).unwrap();
        if let Some(p) = step.picture {
            assert_eq!(p.missing, 0);
            got.push((p.id, p.irap, p.order));
        }
    }
    let (first, irap, order) = got[0];
    assert!(first > 3 && irap);
    assert!(got[1..].iter().all(|g| g.2 > order || g.1), "{got:?}");
    assert!(got.len() < pictures.len() - first as usize, "none was skipped");
}

/// Every way of cutting a clip short, or damaging it, gives an answer or an error.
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
        let pictures = nal::pictures(&whole);
        for cut in 0..whole.len().min(3000) {
            let _ = follow(&whole[..cut]);
        }
        // The headers are at the start of each unit: aim there, and carry on after
        // each error as a player would.
        for _ in 0..2000 {
            let mut data = whole.clone();
            for _ in 0..1 + random() % 4 {
                let units = &pictures[random() as usize % pictures.len()];
                let unit = &units[random() as usize % units.len()];
                let at = unit.start + random() as usize % unit.len().min(60);
                data[at] = if random() & 1 == 0 { random() as u8 } else { data[at] ^ (1 << (random() % 8)) };
            }
            let (mut s, mut shown) = (Sequence::new(), HashSet::new());
            for (i, units) in pictures.iter().enumerate() {
                let Ok(step) = s.next(&data, units, i as u64) else { continue };
                if let Some(p) = &step.picture {
                    assert!(p.kept.len() <= 16);
                    let places = p.before.iter().chain(&p.after).chain(&p.long_term);
                    let lists = p.slices.iter().flat_map(|s| s.lists.iter().flatten());
                    assert!(places.chain(lists).all(|&i| usize::from(i) < p.kept.len()));
                    assert!(p.slices.iter().all(|s| s.data <= s.unit.len()));
                    assert!(p.slices.iter().all(|s| s.header.refs.iter().all(|&r| r <= 16)));
                }
                for id in step.show {
                    assert!(shown.insert(id), "{name}: {id} shown twice");
                }
            }
        }
    }
}
