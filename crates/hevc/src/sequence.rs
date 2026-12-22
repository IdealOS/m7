//! Following a stream picture by picture: which parameter sets apply, each picture's
//! place in display order, which earlier pictures it refers to (8.3), and when each
//! is to be shown (C.5.2).

use std::ops::Range;
use std::sync::Arc;

use crate::params::{MAX_DPB, Pps, Sps};
use crate::slice::{self, Kind, SliceHeader};
use crate::{Error, nal};

/// A picture kept to refer to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reference {
    /// As the caller named it (see [`Sequence::next`]).
    pub id: u64,
    /// Its place in display order, counted from the start of its sequence.
    pub order: i32,
    pub long_term: bool,
}

/// One slice segment of a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub nal: nal::Header,
    pub header: SliceHeader,
    /// Its NAL unit in the access unit given, and where in that its data starts.
    pub unit: Range<usize>,
    pub data: usize,
    /// Its lists of references, as places in [`Picture::kept`].
    pub lists: [Vec<u8>; 2],
}

/// A picture to decode, and all there is to know to do it.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub id: u64,
    pub sps: Arc<Sps>,
    pub pps: Arc<Pps>,
    pub order: i32,
    pub irap: bool,
    pub idr: bool,
    pub slices: Vec<Slice>,
    /// Every picture still to be kept, those only later pictures use included.
    pub kept: Vec<Reference>,
    /// The places in `kept` of the short-term references this uses that are shown
    /// before it, those shown after, and the long-term ones.
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub long_term: Vec<u8>,
    /// How many of the pictures it needs weren't there, so that another stands in.
    pub missing: usize,
}

/// What an access unit came to.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    /// The picture to decode; none if it can't be (a leading picture whose references
    /// come before where decoding started) or the unit held none.
    pub picture: Option<Picture>,
    /// Pictures whose turn it is to be shown, in order. This one may be among them.
    pub show: Vec<u64>,
}

#[derive(Debug, Clone, Copy)]
struct Kept {
    id: u64,
    order: i32,
    reference: bool,
    long_term: bool,
    /// Still to be shown, and how many pictures have been decoded since.
    waiting: Option<u32>,
}

/// Where a stream is.
#[derive(Debug, Default)]
pub struct Sequence {
    sps: [Option<Arc<Sps>>; 16],
    // Boxed, as there are 64.
    pps: Vec<Option<Arc<Pps>>>,
    active: Option<Arc<Sps>>,
    kept: Vec<Kept>,
    /// The order count the next picture's is worked out from.
    anchor: i32,
    /// Decoding goes on from pictures before (not at a start, nor after a stream's end).
    going: bool,
    /// Leading pictures of the last random access point are skipped.
    skip_leading: bool,
}

impl Sequence {
    pub fn new() -> Sequence {
        Sequence { pps: vec![None; 64], ..Default::default() }
    }

    /// Take in parameter sets given apart from the pictures, as a file's header has
    /// them. Other units are ignored.
    pub fn parameters(&mut self, unit: &[u8]) -> Result<(), Error> {
        let header = nal::Header::of(unit)?;
        if header.layer != 0 {
            return Ok(());
        }
        match header.kind {
            nal::SPS => {
                let sps = Arc::new(Sps::read(unit)?);
                let slot = &mut self.sps[usize::from(sps.id)];
                // The same again (many streams repeat them) keeps the one in use.
                if slot.as_ref() != Some(&sps) {
                    *slot = Some(sps);
                }
            }
            nal::PPS => {
                let pps = Arc::new(Pps::read(unit)?);
                let slot = &mut self.pps[usize::from(pps.id)];
                if slot.as_ref() != Some(&pps) {
                    *slot = Some(pps);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The parameter sets of the pictures so far, or else the only ones there are.
    pub fn sps(&self) -> Option<&Arc<Sps>> {
        self.active.as_ref().or_else(|| self.sps.iter().flatten().next())
    }

    /// Start again somewhere else (a seek): the pictures so far are forgotten, and
    /// decoding goes on from the next random access point.
    pub fn restart(&mut self) {
        self.kept.clear();
        self.going = false;
    }

    /// Whether picture `id` is still needed, to refer to or to show.
    pub fn needs(&self, id: u64) -> bool {
        self.kept.iter().any(|k| k.id == id)
    }

    /// The stream is over: the pictures still to be shown, in order.
    pub fn finish(&mut self) -> Vec<u64> {
        let mut out = Vec::new();
        self.show(&mut out, |_| true);
        self.restart();
        out
    }

    /// Follow one access unit: `units` are where its NAL units are in `data`, and `id`
    /// a name for its picture, one not used for any still needed.
    ///
    /// On an error the picture is lost; the next can still be tried.
    pub fn next(&mut self, data: &[u8], units: &[Range<usize>], id: u64) -> Result<Step, Error> {
        let mut step = Step::default();
        let mut slices: Vec<(nal::Header, SliceHeader, Range<usize>, usize)> = Vec::new();
        let mut ended = false;
        for unit in units {
            let bytes = data.get(unit.clone()).ok_or(Error::Short)?;
            let header = nal::Header::of(bytes)?;
            if header.layer != 0 {
                continue;
            }
            match header.kind {
                nal::SPS | nal::PPS if slices.is_empty() => self.parameters(bytes)?,
                nal::EOS | nal::EOB if slices.is_empty() => self.going = false,
                nal::EOS | nal::EOB => ended = true,
                _ if header.is_slice() => {
                    let sets = |n: u8| {
                        let pps = self.pps.get(usize::from(n))?.clone()?;
                        Some((self.sps[usize::from(pps.sps_id)].clone()?, pps))
                    };
                    let before = slices.last().map(|s| &s.1);
                    let (h, at) = slice::read(bytes, sets, before)?;
                    if h.first_in_picture != slices.is_empty() {
                        return Err(Error::Bad("a picture without its first slice"));
                    }
                    if let Some((n, first, ..)) = slices.first() {
                        let same = first.pps_id == h.pps_id
                            && first.order_lsb == h.order_lsb
                            && n.kind == header.kind;
                        if !same || before.is_some_and(|b| b.address >= h.address) {
                            return Err(Error::Bad("slices of different pictures"));
                        }
                    }
                    slices.push((header, h, unit.clone(), at));
                }
                _ => {}
            }
        }
        if !slices.is_empty() {
            step.picture = self.picture(slices, id, &mut step.show)?;
        }
        if ended {
            self.going = false;
        }
        Ok(step)
    }

    fn picture(
        &mut self,
        slices: Vec<(nal::Header, SliceHeader, Range<usize>, usize)>,
        id: u64,
        show: &mut Vec<u64>,
    ) -> Result<Option<Picture>, Error> {
        let (header, first) = (slices[0].0, slices[0].1.clone());
        let pps = self.pps[usize::from(first.pps_id)].clone().ok_or(Error::Bad("a PPS"))?;
        let sps = self.sps[usize::from(pps.sps_id)].clone().ok_or(Error::Bad("an SPS"))?;
        if let Some(t) = &pps.tiles {
            t.layout(sps.ctbs())?;
        }
        // Decoding can only start at a random access point, and there afresh.
        let afresh = header.is_irap() && (header.is_idr() || header.kind <= nal::BLA_N_LP || !self.going);
        if !header.is_irap() && !self.going {
            return Ok(None);
        }
        if header.is_irap() {
            self.skip_leading = afresh;
        }
        if header.is_rasl() && self.skip_leading {
            return Ok(None);
        }
        if afresh {
            // Pictures not yet shown are shown now, even where the stream says it's
            // all the same to it (no_output_of_prior_pics_flag): each is a sample of
            // its file, with a time of its own.
            self.show(show, |_| true);
            self.kept.clear();
        } else if self.active.as_ref() != Some(&sps) {
            return Err(Error::Bad("new parameters partway through a sequence"));
        }
        self.active = Some(sps.clone());
        self.going = true;

        // 8.3.1: the order's high bits, from the last anchor's.
        let lsb = first.order_lsb as i32;
        let period = 1 << sps.log2_max_order_lsb;
        let msb = if afresh {
            0
        } else {
            let (before_lsb, before_msb) = (self.anchor & (period - 1), self.anchor & !(period - 1));
            let half = period / 2;
            let step = if lsb < before_lsb && before_lsb - lsb >= half {
                period
            } else if lsb > before_lsb && lsb - before_lsb > half {
                -period
            } else {
                0
            };
            before_msb.checked_add(step).ok_or(Error::Bad("a picture's order"))?
        };
        let order = msb + lsb;
        if header.is_order_anchor() {
            self.anchor = order;
        }

        // 8.3.2: which pictures to keep, and which this one uses.
        let mut sets: [Vec<(Kept, bool)>; 3] = Default::default();
        let mut missing = 0;
        if !header.is_idr() && !afresh {
            for l in &first.long_term {
                let find = |k: &&Kept| {
                    k.reference
                        && if l.whole {
                            k.order == order.wrapping_add(l.order)
                        } else {
                            k.order & (period - 1) == l.order
                        }
                };
                self.keep(&mut sets[2], &mut missing, find, l.used, true, order);
            }
            for (set, deltas) in [(0, &first.short_term.before), (1, &first.short_term.after)] {
                for d in deltas {
                    let find =
                        |k: &&Kept| k.reference && !k.long_term && k.order == order.wrapping_add(d.delta);
                    self.keep(&mut sets[set], &mut missing, find, d.used, false, order);
                }
            }
        }
        let mut kept: Vec<Reference> = Vec::new();
        let mut places: [Vec<u8>; 3] = Default::default();
        for (set, places) in sets.iter().zip(&mut places) {
            for (k, used) in set {
                let place = kept.iter().position(|r| r.id == k.id).unwrap_or_else(|| {
                    kept.push(Reference { id: k.id, order: k.order, long_term: k.long_term });
                    kept.len() - 1
                });
                if *used {
                    places.push(place as u8);
                }
            }
        }
        for k in &mut self.kept {
            let now = kept.iter().find(|r| r.id == k.id);
            (k.reference, k.long_term) = (now.is_some(), now.is_some_and(|r| r.long_term));
        }
        let [before, after, long_term] = places;
        if slices.iter().any(|s| s.1.kind != Kind::I) && before.len() + after.len() + long_term.len() == 0 {
            return Err(Error::Bad("a picture whose references are all missing"));
        }

        // C.5.2.2: make room, showing what's due.
        self.kept.retain(|k| k.reference || k.waiting.is_some());
        while self.due(&sps) || self.kept.len() >= sps.max_kept.into() {
            if !self.show_next(show) {
                break;
            }
        }
        // More than the stream says it keeps: it lies, or pictures went missing.
        while self.kept.len() >= MAX_DPB {
            let oldest = self.kept.iter().enumerate().min_by_key(|(_, k)| k.order).map(|(i, _)| i);
            self.kept.remove(oldest.unwrap_or(0));
        }

        let slices = slices
            .into_iter()
            .map(|(nal, header, unit, data)| {
                let lists = lists(&header, &before, &after, &long_term);
                Slice { nal, header, unit, data, lists }
            })
            .collect();
        // C.5.2.3: this picture waits its turn too.
        for k in &mut self.kept {
            k.waiting = k.waiting.map(|n| n + 1);
        }
        let waiting = first.output.then_some(0);
        self.kept.push(Kept { id, order, reference: true, long_term: false, waiting });
        while self.due(&sps) && self.show_next(show) {}
        Ok(Some(Picture {
            id,
            sps,
            pps,
            order,
            irap: header.is_irap(),
            idr: header.is_idr(),
            slices,
            kept,
            before,
            after,
            long_term,
            missing,
        }))
    }

    /// Add the picture `find` finds to `set`. If it's missing and `used`, the nearest
    /// there is stands in, as a picture somewhat wrong beats none.
    fn keep(
        &self,
        set: &mut Vec<(Kept, bool)>,
        missing: &mut usize,
        find: impl Fn(&&Kept) -> bool,
        used: bool,
        long_term: bool,
        order: i32,
    ) {
        let found = self.kept.iter().find(find).copied();
        let found = found.or_else(|| {
            *missing += usize::from(used);
            let nearest = self.kept.iter().filter(|k| used && k.reference);
            nearest.min_by_key(|k| k.order.abs_diff(order)).copied()
        });
        set.extend(found.map(|k| (Kept { long_term, ..k }, used)));
    }

    /// Whether more wait to be shown, or one has waited longer, than the stream allows.
    fn due(&self, sps: &Sps) -> bool {
        let waiting = || self.kept.iter().filter_map(|k| k.waiting);
        // SpsMaxLatencyPictures (7-9).
        let longest = sps.max_latency_plus1.checked_sub(1).map(|n| u64::from(n) + u64::from(sps.max_reorder));
        waiting().count() > sps.max_reorder.into()
            || longest.is_some_and(|most| waiting().any(|n| u64::from(n) >= most))
    }

    /// Show the first in order of those waiting.
    fn show_next(&mut self, show: &mut Vec<u64>) -> bool {
        let Some(next) = self.kept.iter_mut().filter(|k| k.waiting.is_some()).min_by_key(|k| k.order) else {
            return false;
        };
        show.push(next.id);
        next.waiting = None;
        self.kept.retain(|k| k.reference || k.waiting.is_some());
        true
    }

    fn show(&mut self, show: &mut Vec<u64>, more: impl Fn(&Sequence) -> bool) {
        while more(self) && self.show_next(show) {}
    }
}

/// A slice's two lists (8.3.4), from the places of the pictures it can use.
fn lists(h: &SliceHeader, before: &[u8], after: &[u8], long_term: &[u8]) -> [Vec<u8>; 2] {
    let mut out: [Vec<u8>; 2] = Default::default();
    for (l, out) in out.iter_mut().enumerate() {
        let (near, far) = if l == 0 { (before, after) } else { (after, before) };
        let all: Vec<u8> = near.iter().chain(far).chain(long_term).copied().collect();
        if all.is_empty() {
            continue;
        }
        *out = match &h.modified[l] {
            // Each was checked against how many there should be.
            Some(m) => m.iter().map(|&n| all[usize::from(n) % all.len()]).collect(),
            None => all.iter().cycle().take(h.refs[l].into()).copied().collect(),
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::write::Writer;
    use crate::slice::Weight;

    /// 64x64, long-term pictures allowed (one at 0 by number), 4 bits of order.
    fn sps() -> Vec<u8> {
        let mut w = Writer::default();
        w.u(4, 0).u(3, 0).u(1, 1);
        w.u(8, 1).u(32, 1 << 30).u(32, 0).u(16, 0).u(8, 93);
        w.ue(0).ue(1).ue(64).ue(64).u(1, 0).ue(0).ue(0).ue(0).u(1, 1).ue(4).ue(0).ue(0);
        w.ue(0).ue(1).ue(0).ue(1).ue(0).ue(0).u(1, 0).u(1, 0).u(1, 0).u(1, 0);
        // One short-term set: the picture before.
        w.ue(1).ue(1).ue(0).ue(0).u(1, 1);
        w.u(1, 1).ue(1).u(4, 0).u(1, 1);
        w.u(1, 0).u(1, 0).u(1, 0).u(1, 0);
        w.unit(nal::SPS)
    }

    /// Weighted prediction, lists that can be reordered.
    fn pps() -> Vec<u8> {
        let mut w = Writer::default();
        w.ue(0).ue(0).u(1, 0).u(1, 0).u(3, 0).u(1, 0).u(1, 0).ue(0).ue(0).se(0);
        w.u(1, 0).u(1, 0).u(1, 0).se(0).se(0).u(1, 0).u(1, 1).u(1, 0).u(1, 0).u(1, 0).u(1, 0);
        w.u(1, 0).u(1, 0).u(1, 0).u(1, 1).ue(0).u(1, 0).u(1, 0);
        w.unit(nal::PPS)
    }

    fn next(s: &mut Sequence, unit: &[u8], id: u64) -> Result<Step, Error> {
        s.next(unit, std::slice::from_ref(&(0..unit.len())), id)
    }

    fn idr() -> Vec<u8> {
        Writer::default().u(1, 1).u(1, 0).ue(0).ue(2).se(0).unit(nal::IDR_W_RADL)
    }

    /// The start of a P slice: the picture before, and long-term pictures as `long`
    /// writes them.
    fn p(order: u32, long: impl Fn(&mut Writer)) -> Writer {
        let mut w = Writer::default();
        w.u(1, 1).ue(0).ue(1).u(4, order & 15).u(1, 1);
        long(&mut w);
        w
    }

    fn begun() -> Sequence {
        let mut s = Sequence::new();
        s.parameters(&sps()).unwrap();
        s.parameters(&pps()).unwrap();
        assert_eq!(next(&mut s, &idr(), 0).unwrap().show, [0]);
        s
    }

    #[test]
    fn long_term_references_reordered_and_weighted() {
        let mut s = begun();
        for i in 1..20 {
            // The first by number until the order's low bits come round again, then in full.
            let mut w = p(i, |w| match i {
                1 => _ = w.ue(0).ue(0),
                2..16 => _ = w.ue(1).ue(0).u(1, 0),
                _ => _ = w.ue(1).ue(0).u(1, 1).ue(1),
            });
            // Two references, the long-term one first.
            w.u(1, 1).ue(1);
            if i > 1 {
                w.u(1, 1).u(1, 1).u(1, 0);
                // Weights: 1/2 for the first's luma, the second's Cb and Cr moved.
                w.ue(1).se(0).flags(&[1, 0, 0, 1]);
                w.se(-1).se(3).se(1).se(0).se(0).se(-5);
            } else {
                // Only the one before to use, twice.
                w.ue(1).se(0).flags(&[0, 0, 0, 0]);
            }
            let unit = w.ue(0).se(2).unit(1);
            let pic = next(&mut s, &unit, i.into()).unwrap().picture.unwrap();
            assert_eq!((pic.order, pic.slices[0].header.qp_delta), (i as i32, 2));
            if i == 1 {
                continue;
            }
            let of = |n: u8| pic.kept[usize::from(n)];
            let [first, second] = pic.slices[0].lists[0][..] else { panic!("{:?}", pic.slices[0].lists) };
            assert_eq!(of(first), Reference { id: 0, order: 0, long_term: true });
            assert_eq!(of(second), Reference { id: u64::from(i) - 1, order: i as i32 - 1, long_term: false });
            assert_eq!((&pic.before, &pic.long_term), (&vec![second], &vec![first]));
            let weights = pic.slices[0].header.weights.as_ref().unwrap();
            assert_eq!((weights.log2_denominator_luma, weights.log2_denominator_chroma), (1, 1));
            assert_eq!(weights.lists[0][0], Weight { delta: [-1, 0, 0], offset: [3, 0, 0] });
            // Cb: 1.5 times about 128 is 64 too high.
            assert_eq!(weights.lists[0][1], Weight { delta: [0, 1, 0], offset: [0, -64, -5] });
        }
    }

    #[test]
    fn a_missing_reference_is_stood_in_for() {
        let mut s = begun();
        // Picture 2, when 1 never came.
        let unit = p(2, |w| _ = w.ue(0).ue(0)).u(1, 0).ue(0).se(0).flags(&[0, 0]).ue(0).se(0).unit(1);
        let pic = next(&mut s, &unit, 2).unwrap().picture.unwrap();
        assert_eq!((pic.missing, &pic.before, pic.kept[0].id), (1, &vec![0], 0));
        assert!(s.needs(2) && s.needs(0));
        s.restart();
        assert!(!s.needs(2));
    }

    #[test]
    fn what_breaks_the_rules_is_an_error() {
        let mut s = Sequence::new();
        assert!(next(&mut s, &idr(), 0).is_err(), "no parameter sets");
        let mut s = begun();
        // A slice with an address, but no first one before it.
        let unit = Writer::default().u(1, 0).ue(0).u(2, 1).ue(2).u(4, 1).u(1, 1).se(0).unit(1);
        assert!(next(&mut s, &unit, 1).is_err());
        // Too many long-term pictures.
        assert!(next(&mut s, &p(1, |w| _ = w.ue(0).ue(16)).unit(1), 1).is_err());
    }
}
