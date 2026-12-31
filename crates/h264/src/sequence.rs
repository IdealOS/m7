//! Following a stream picture by picture: which parameter sets apply, each picture's
//! place in display order (8.2.1), which earlier pictures each slice refers to (8.2.4),
//! which are kept after it (8.2.5), and when each is to be shown (C.4).

use std::ops::Range;
use std::sync::Arc;

use crate::params::{MAX_DPB, Order, Pps, Sps};
use crate::slice::{self, Kind, Marking, Move, SliceHeader};
use crate::{Error, nal};

/// A picture kept to refer to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reference {
    /// As the caller named it (see [`Sequence::next`]).
    pub id: u64,
    /// The places in display order of its two fields, the top one first.
    pub order: [i32; 2],
    /// The number its slices gave it, or if it's kept for long, its place among those.
    pub number: u32,
    pub long_term: bool,
}

/// One slice of a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub header: SliceHeader,
    /// Its unit in the access unit given.
    pub unit: Range<usize>,
    /// Its lists of references, as places in [`Picture::kept`].
    pub lists: [Vec<u8>; 2],
}

/// A picture to decode, and all there is to know to do it.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub id: u64,
    pub sps: Arc<Sps>,
    pub pps: Arc<Pps>,
    pub idr: bool,
    /// Whether any later picture may refer to it.
    pub reference: bool,
    pub frame_num: u32,
    /// The places in display order of its two fields, the top one first.
    pub order: [i32; 2],
    pub slices: Vec<Slice>,
    /// Every picture it could refer to.
    pub kept: Vec<Reference>,
    /// How many of the pictures its slices need weren't there, so that another stands in.
    pub missing: usize,
}

/// What an access unit came to.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    /// The picture to decode; none if it can't be (it comes before one decoding can
    /// start at, or before that one in display order) or the unit held none.
    pub picture: Option<Picture>,
    /// Pictures whose turn it is to be shown, in order. This one may be among them.
    pub show: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Use {
    /// Nothing refers to it any more.
    None,
    Short,
    /// In this place.
    Long(u32),
}

#[derive(Debug, Clone, Copy)]
struct Kept {
    /// `None` is a picture left out on purpose, its number passed over: nothing is to
    /// refer to it.
    id: Option<u64>,
    /// It was lost, and `id` is another in its place.
    lost: bool,
    order: [i32; 2],
    frame_num: u32,
    used: Use,
    /// Still to be shown.
    waiting: bool,
}

impl Kept {
    /// A frame's place is its earlier field's.
    fn order(&self) -> i32 {
        self.order[0].min(self.order[1])
    }

    /// Its number as seen from picture `frame_num`, below that one's however often numbers
    /// have started from 0 again between them (FrameNumWrap).
    fn number(&self, frame_num: u32, sps: &Sps) -> i32 {
        let period = if self.frame_num > frame_num { 1 << sps.log2_max_frame_num } else { 0 };
        self.frame_num as i32 - period
    }
}

/// Where a stream is.
#[derive(Debug, Default)]
pub struct Sequence {
    sps: Vec<Option<Arc<Sps>>>,
    pps: Vec<Option<Arc<Pps>>>,
    active: Option<Arc<Sps>>,
    kept: Vec<Kept>,
    /// The number of the last picture that others may refer to, and of the last of any
    /// kind, with what's been added for the times it wrapped.
    last_reference: u32,
    last: (u32, i32),
    /// The high and low bits of the last reference's order.
    anchor: (i32, i32),
    /// Decoding goes on from pictures before (not at a start, nor after a stream's end).
    going: bool,
    /// Started at a picture that isn't an IDR: those shown before this are skipped, as
    /// they may refer to what came before it.
    skip_before: Option<i32>,
}

impl Sequence {
    pub fn new() -> Sequence {
        Sequence { sps: vec![None; 32], pps: vec![None; 256], ..Default::default() }
    }

    /// Take in parameter sets given apart from the pictures, as a file's header has
    /// them. Other units are ignored.
    pub fn parameters(&mut self, unit: &[u8]) -> Result<(), Error> {
        match nal::Header::of(unit)?.kind {
            nal::SPS => {
                let sps = Arc::new(Sps::read(unit)?);
                let slot = &mut self.sps[usize::from(sps.id)];
                // The same again (many streams repeat them) keeps the one in use.
                if slot.as_ref() != Some(&sps) {
                    *slot = Some(sps);
                }
            }
            nal::PPS => {
                let pps = Arc::new(Pps::read(unit, |id| self.sps[usize::from(id)].as_deref())?);
                let slot = &mut self.pps[usize::from(pps.id)];
                if slot.as_ref() != Some(&pps) {
                    *slot = Some(pps);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The parameter set of the pictures so far, or else the first there is.
    pub fn sps(&self) -> Option<&Arc<Sps>> {
        self.active.as_ref().or_else(|| self.sps.iter().flatten().next())
    }

    /// Start again somewhere else (a seek): the pictures so far are forgotten, and
    /// decoding goes on from the next picture it can start at.
    pub fn restart(&mut self) {
        self.kept.clear();
        self.going = false;
    }

    /// Whether picture `id` is still needed once the last one given is decoded, to refer
    /// to or to show. (That one itself may refer to pictures nothing needs after it:
    /// they're in its [`Picture::kept`].)
    pub fn needs(&self, id: u64) -> bool {
        self.kept.iter().any(|k| k.id == Some(id))
    }

    /// The stream is over: the pictures still to be shown, in order.
    pub fn finish(&mut self) -> Vec<u64> {
        let mut out = Vec::new();
        while self.show_next(&mut out) {}
        self.restart();
        out
    }

    /// Follow one access unit: `units` are where its NAL units are in `data`, and `id`
    /// a name for its picture, one not used for any still needed.
    ///
    /// On an error the picture is lost; the next can still be tried.
    pub fn next(&mut self, data: &[u8], units: &[Range<usize>], id: u64) -> Result<Step, Error> {
        let mut step = Step::default();
        let mut slices: Vec<(nal::Header, SliceHeader, Range<usize>)> = Vec::new();
        let mut ended = false;
        for unit in units {
            let bytes = data.get(unit.clone()).ok_or(Error::Short)?;
            let header = nal::Header::of(bytes)?;
            match header.kind {
                nal::SPS | nal::PPS if slices.is_empty() => self.parameters(bytes)?,
                nal::END_OF_SEQUENCE | nal::END_OF_STREAM if slices.is_empty() => self.going = false,
                nal::END_OF_SEQUENCE | nal::END_OF_STREAM => ended = true,
                nal::PARTITION_A..=nal::PARTITION_C => {
                    return Err(Error::Unsupported("H.264 in data partitions"));
                }
                _ if header.is_slice() => {
                    let h = slice::read(bytes, |n| {
                        let pps = self.pps[usize::from(n)].as_deref()?;
                        Some((self.sps[usize::from(pps.sps_id)].as_deref()?, pps))
                    })?;
                    if h.redundant {
                        continue;
                    }
                    match slices.last() {
                        None if h.first != 0 => return Err(Error::Bad("a picture without its first slice")),
                        Some((n, before, _)) => self.same_picture((n, before), (&header, &h))?,
                        None => {}
                    }
                    slices.push((header, h, unit.clone()));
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

    /// Whether slice `b`, after slice `a`, is of the same picture (7.4.1.2.4).
    fn same_picture(
        &self,
        a: (&nal::Header, &SliceHeader),
        b: (&nal::Header, &SliceHeader),
    ) -> Result<(), Error> {
        let of = |(n, h): (&nal::Header, &SliceHeader)| {
            (n.is_idr(), n.reference, h.frame_num, h.idr_id, h.order_lsb, h.order_delta)
        };
        if of(a) != of(b) || a.1.first >= b.1.first && a.1.colour_plane == b.1.colour_plane {
            return Err(Error::Bad("slices of different pictures"));
        }
        // They may differ, but decoders are told of one for the whole picture.
        let sets = [a.1, b.1].map(|h| self.pps[usize::from(h.pps_id)].as_deref());
        if a.1.pps_id != b.1.pps_id && !matches!(sets, [Some(a), Some(b)] if a.same(b)) {
            return Err(Error::Unsupported("an H.264 picture with several parameter sets"));
        }
        Ok(())
    }

    fn picture(
        &mut self,
        slices: Vec<(nal::Header, SliceHeader, Range<usize>)>,
        id: u64,
        show: &mut Vec<u64>,
    ) -> Result<Option<Picture>, Error> {
        let (header, first) = (slices[0].0, slices[0].1.clone());
        let pps = self.pps[usize::from(first.pps_id)].clone().ok_or(Error::Bad("a PPS"))?;
        let sps = self.sps[usize::from(pps.sps_id)].clone().ok_or(Error::Bad("an SPS"))?;
        let idr = header.is_idr();
        if !self.going && !idr && slices.iter().any(|s| s.1.kind != Kind::I) {
            return Ok(None);
        }
        let afresh = idr || !self.going;
        if afresh {
            // Pictures not yet shown are shown now, even where the stream says it's all
            // the same to it (no_output_of_prior_pics_flag): each is a sample of its
            // file, with a time of its own.
            while self.show_next(show) {}
            self.kept.clear();
            (self.last_reference, self.last, self.anchor) = (0, (0, 0), (0, 0));
            if !idr {
                self.last_reference = first.frame_num;
                self.last.0 = first.frame_num;
            }
        } else if self.active.as_ref() != Some(&sps) {
            return Err(Error::Bad("new parameters partway through a sequence"));
        }
        self.active = Some(sps.clone());
        self.going = true;

        if !afresh {
            self.passed_over(&sps, first.frame_num);
        }
        let order = self.order(&sps, &first, header, afresh)?;
        let place = order[0].min(order[1]);
        if afresh {
            self.skip_before = (!idr).then_some(place);
        }
        if self.skip_before.is_some_and(|start| place < start) {
            return Ok(None);
        }

        // Which pictures there are to refer to, and each slice's lists of them.
        let kept: Vec<Reference> = self
            .kept
            .iter()
            .filter_map(|k| {
                let (number, long_term) = match k.used {
                    Use::None => return None,
                    Use::Short => (k.frame_num, false),
                    Use::Long(place) => (place, true),
                };
                Some(Reference { id: k.id?, order: k.order, number, long_term })
            })
            .collect();
        let mut missing = 0;
        let mut out = Vec::with_capacity(slices.len());
        for (_, h, unit) in slices {
            let lists = self.lists(&sps, &h, place, &kept, &mut missing)?;
            out.push(Slice { header: h, unit, lists });
        }

        let mut now = Kept {
            id: Some(id),
            lost: false,
            order,
            frame_num: first.frame_num,
            used: if header.reference { Use::Short } else { Use::None },
            waiting: true,
        };
        if header.reference {
            self.mark(&sps, &first, idr, &mut now, show);
        }
        self.last.0 = now.frame_num;
        if header.reference {
            self.last_reference = now.frame_num;
        }
        self.store(&sps, now, show);
        Ok(Some(Picture {
            id,
            sps,
            pps,
            idr,
            reference: header.reference,
            frame_num: first.frame_num,
            order,
            slices: out,
            kept,
            missing,
        }))
    }

    /// 8.2.5.2: numbers between the last reference's and this picture's are of pictures
    /// left out on purpose, or if that's not allowed, lost. Either way they push out older
    /// ones. The last there is stands in for those lost, as a picture somewhat wrong
    /// beats none.
    fn passed_over(&mut self, sps: &Sps, frame_num: u32) {
        let period = 1u32 << sps.log2_max_frame_num;
        let ahead = |n: u32| frame_num.wrapping_sub(n) & (period - 1);
        if frame_num == self.last_reference || ahead(self.last_reference) == 1 {
            return;
        }
        // Only as many as are kept make a difference.
        let count = (ahead(self.last_reference) - 1).min(u32::from(sps.max_refs).max(1));
        let lost = !sps.gaps_allowed;
        let (id, order) = match self.kept.iter().rfind(|k| lost && k.used != Use::None) {
            Some(last) => (last.id, last.order),
            None => (None, [0; 2]),
        };
        for back in (1..=count).rev() {
            let n = frame_num.wrapping_sub(back) & (period - 1);
            self.slide(sps, n);
            self.kept.push(Kept { id, lost, order, frame_num: n, used: Use::Short, waiting: false });
        }
        let n = frame_num.wrapping_sub(1) & (period - 1);
        if self.last.0 > n {
            self.last.1 = self.last.1.wrapping_add(period as i32);
        }
        self.last.0 = n;
        self.last_reference = n;
    }

    /// 8.2.1: the places in display order of the picture's two fields.
    fn order(
        &mut self,
        sps: &Sps,
        h: &SliceHeader,
        header: nal::Header,
        afresh: bool,
    ) -> Result<[i32; 2], Error> {
        let wrapped = if !afresh && self.last.0 > h.frame_num {
            self.last.1.checked_add(1 << sps.log2_max_frame_num).ok_or(Error::Bad("a picture's order"))?
        } else {
            self.last.1
        };
        self.last.1 = wrapped;
        // Wide enough that nothing here overflows, then checked.
        let number = i64::from(wrapped) + i64::from(h.frame_num);
        let delta = h.order_delta.map(i64::from);
        let order = match &sps.order {
            Order::Lsb { log2_max } => {
                let (lsb, period) = (h.order_lsb as i32, 1i32 << log2_max);
                let (msb, before) = self.anchor;
                let msb = if afresh {
                    0
                } else if lsb < before && before - lsb >= period / 2 {
                    msb.checked_add(period).ok_or(Error::Bad("a picture's order"))?
                } else if lsb > before && lsb - before > period / 2 {
                    msb.checked_sub(period).ok_or(Error::Bad("a picture's order"))?
                } else {
                    msb
                };
                if header.reference {
                    self.anchor = (msb, lsb);
                }
                let top = i64::from(msb) + i64::from(lsb);
                [top, top + delta[0]]
            }
            Order::Cycle { non_reference, top_to_bottom, steps, .. } => {
                let mut n = if steps.is_empty() { 0 } else { number };
                if !header.reference && n > 0 {
                    n -= 1;
                }
                let mut expected = 0;
                if n > 0 {
                    let (cycles, rest) = ((n - 1) / steps.len() as i64, (n - 1) % steps.len() as i64);
                    let sum = |s: &[i32]| s.iter().map(|&n| i64::from(n)).sum::<i64>();
                    // 32 bits, 255 steps and 33 bits: within 64 with care.
                    expected =
                        cycles.saturating_mul(sum(steps)).saturating_add(sum(&steps[..=rest as usize]));
                }
                if !header.reference {
                    expected = expected.saturating_add((*non_reference).into());
                }
                let top = expected.saturating_add(delta[0]);
                [top, top.saturating_add(i64::from(*top_to_bottom) + delta[1])]
            }
            Order::Decoding => [2 * number - i64::from(!header.reference); 2],
        };
        // Differences between any two fit in 32 bits too.
        let fits = |n: i64| i32::try_from(n).ok().filter(|n| n.unsigned_abs() < 1 << 30);
        match order.map(fits) {
            [Some(top), Some(bottom)] => Ok([top, bottom]),
            _ => Err(Error::Bad("a picture's order")),
        }
    }

    /// 8.2.4: a slice's lists of references, as places in `kept`, those of the pictures
    /// there are.
    fn lists(
        &self,
        sps: &Sps,
        h: &SliceHeader,
        place: i32,
        kept: &[Reference],
        missing: &mut usize,
    ) -> Result<[Vec<u8>; 2], Error> {
        let mut out: [Vec<u8>; 2] = Default::default();
        if h.kind == Kind::I {
            return Ok(out);
        }
        if kept.is_empty() {
            return Err(Error::Bad("a picture whose references are all missing"));
        }
        let period = 1i32 << sps.log2_max_frame_num;
        let frame_num = h.frame_num as i32;
        let wrap = |k: &Kept| k.number(h.frame_num, sps);
        let of = |long: bool| {
            self.kept.iter().filter(move |k| matches!(k.used, Use::Long(_)) == long && k.used != Use::None)
        };
        let long_place = |k: &Kept| if let Use::Long(p) = k.used { p } else { 0 };
        let mut long: Vec<&Kept> = of(true).collect();
        long.sort_by_key(|k| long_place(k));

        // 8.2.4.2: the usual order.
        let mut usual: [Vec<&Kept>; 2] = Default::default();
        if h.kind == Kind::P {
            usual[0] = of(false).collect();
            usual[0].sort_by_key(|k| -wrap(k));
            usual[0].extend(&long);
        } else {
            // Those left out on purpose have no place in display order.
            let mut before: Vec<&Kept> = of(false).filter(|k| k.id.is_some() && k.order() < place).collect();
            let mut after: Vec<&Kept> = of(false).filter(|k| k.id.is_some() && k.order() >= place).collect();
            before.sort_by_key(|k| -k.order());
            after.sort_by_key(|k| k.order());
            usual[0] = [&before[..], &after, &long].concat();
            usual[1] = [&after[..], &before, &long].concat();
            let same = usual[0].iter().zip(&usual[1]).all(|(a, b)| std::ptr::eq(*a, *b));
            if usual[1].len() > 1 && same {
                usual[1].swap(0, 1);
            }
        }

        for (l, (out, usual)) in out.iter_mut().zip(usual).enumerate() {
            let count = usize::from(h.refs[l]);
            let mut list: Vec<Option<&Kept>> = usual.into_iter().map(Some).collect();
            list.resize(count, None);
            // 8.2.4.3: each step puts a picture in the next place, and those from there
            // on after it, taking it out of where it was.
            let mut from = frame_num;
            for (at, step) in h.moves[l].iter().enumerate().take(count) {
                let found = match step {
                    Move::Short(by) => {
                        from = (from + by).rem_euclid(period);
                        let n = if from > frame_num { from - period } else { from };
                        of(false).find(|k| wrap(k) == n)
                    }
                    Move::Long(n) => of(true).find(|k| long_place(k) == *n),
                };
                list.insert(at, found);
                let mut i = 0;
                list.retain(|k| {
                    i += 1;
                    let same = k.zip(found).is_some_and(|(k, found)| std::ptr::eq(k, found));
                    i <= at + 1 || !same
                });
                list.truncate(count);
            }
            list.resize(count, None);
            // The nearest in display order stands in for one that isn't there, as a
            // picture somewhat wrong beats none.
            let nearest = (0..kept.len())
                .min_by_key(|&i| kept[i].order[0].min(kept[i].order[1]).abs_diff(place))
                .unwrap_or(0) as u8;
            // Entries past what there is are never used by a sound stream: many say they
            // use more than they've sent yet. Nor are those left out on purpose.
            let there = self.kept.iter().filter(|k| k.used != Use::None).count();
            for (i, k) in list.into_iter().enumerate() {
                // `kept` has those of these that are there, in the same order.
                let real = || self.kept.iter().filter(|k| k.used != Use::None && k.id.is_some());
                let found = k.and_then(|k| real().position(|r| std::ptr::eq(r, k)));
                let lost = k.map_or(!sps.gaps_allowed, |k| k.lost);
                *missing += usize::from(lost && i < there.max(h.moves[l].len()));
                out.push(found.map_or(nearest, |i| i as u8));
            }
        }
        Ok(out)
    }

    /// 8.2.5.3: make room for another reference, numbered `frame_num`, by forgetting the
    /// oldest that isn't kept for long.
    fn slide(&mut self, sps: &Sps, frame_num: u32) {
        while self.kept.iter().filter(|k| k.used != Use::None).count() >= usize::from(sps.max_refs).max(1) {
            let short = self.kept.iter_mut().filter(|k| k.used == Use::Short);
            let Some(oldest) = short.min_by_key(|k| k.number(frame_num, sps)) else {
                // All are kept for long, which leaves no room: a broken stream.
                if let Some(k) = self.kept.iter_mut().find(|k| k.used != Use::None) {
                    k.used = Use::None;
                }
                continue;
            };
            oldest.used = Use::None;
        }
        self.kept.retain(|k| k.used != Use::None || k.waiting);
    }

    /// 8.2.5: what becomes of the pictures kept once this one, `now`, is decoded.
    fn mark(&mut self, sps: &Sps, h: &SliceHeader, idr: bool, now: &mut Kept, show: &mut Vec<u64>) {
        if idr {
            if h.idr_long {
                now.used = Use::Long(0);
            }
            return;
        }
        let period = 1u32 << sps.log2_max_frame_num;
        for m in h.marking.iter().flatten() {
            let number = |back: u32| h.frame_num.wrapping_sub(back) & (period - 1);
            let mut forget = |which: &dyn Fn(&Kept) -> bool| {
                self.kept.iter_mut().filter(|k| which(k)).for_each(|k| k.used = Use::None);
            };
            match *m {
                Marking::ForgetShort(back) => {
                    forget(&|k| k.used == Use::Short && k.frame_num == number(back));
                }
                Marking::ForgetLong(place) => forget(&|k| k.used == Use::Long(place)),
                Marking::KeepLong { back, place } => {
                    forget(&|k| k.used == Use::Long(place));
                    let mut short = self.kept.iter_mut().filter(|k| k.used == Use::Short);
                    if let Some(k) = short.find(|k| k.frame_num == number(back)) {
                        k.used = Use::Long(place);
                    }
                }
                Marking::Places(count) => forget(&|k| matches!(k.used, Use::Long(p) if p >= count)),
                Marking::ForgetAll => {
                    forget(&|_| true);
                    // As if at a start: those before are all shown before it, and it's
                    // counted from (8.2.1).
                    while self.show_next(show) {}
                    let least = now.order();
                    now.order = now.order.map(|n| n - least);
                    now.frame_num = 0;
                    self.last = (0, 0);
                    self.anchor = (0, now.order[0]);
                    self.skip_before = None;
                }
                Marking::ThisLong(place) => {
                    forget(&|k| k.used == Use::Long(place));
                    now.used = Use::Long(place);
                }
            }
        }
        // Without being told, or told too little: there's still only so much room.
        self.slide(sps, now.frame_num);
    }

    /// C.4.5: keep picture `now` for as long as it's needed, showing those due.
    fn store(&mut self, sps: &Sps, now: Kept, show: &mut Vec<u64>) {
        self.kept.retain(|k| k.used != Use::None || k.waiting);
        while self.kept.len() >= sps.max_kept() {
            let next = self.kept.iter().filter(|k| k.waiting).map(Kept::order).min();
            if now.used == Use::None && next.is_none_or(|n| now.order() < n) {
                // Nothing needs it later, and it's next.
                show.extend(now.id);
                return;
            }
            if !self.show_next(show) {
                break;
            }
        }
        self.kept.push(now);
        while self.kept.iter().filter(|k| k.waiting).count() > sps.max_reorder() {
            self.show_next(show);
        }
        debug_assert!(self.kept.len() <= MAX_DPB + 1);
    }

    /// Show the first in order of those waiting.
    fn show_next(&mut self, show: &mut Vec<u64>) -> bool {
        let Some(next) = self.kept.iter_mut().filter(|k| k.waiting).min_by_key(|k| k.order()) else {
            return false;
        };
        show.extend(next.id);
        next.waiting = false;
        self.kept.retain(|k| k.used != Use::None || k.waiting);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a unit's bits. (Nothing here has two zero bytes in a row to escape.)
    #[derive(Default, Clone)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn u(mut self, bits: u32, v: u32) -> Self {
            self.0.extend((0..bits).rev().map(|i| v >> i & 1 == 1));
            self
        }

        fn ue(self, v: u32) -> Self {
            let len = (v + 1).ilog2();
            self.u(len, 0).u(len + 1, v + 1)
        }

        fn se(self, v: i32) -> Self {
            self.ue(if v > 0 { 2 * v as u32 - 1 } else { 2 * v.unsigned_abs() })
        }

        fn unit(&self, header: u8) -> Vec<u8> {
            let mut bits = self.0.clone();
            bits.push(true);
            let byte = |b: &[bool]| b.iter().enumerate().fold(0, |v, (i, &on)| v | u8::from(on) << (7 - i));
            let out: Vec<u8> = std::iter::once(header).chain(bits.chunks(8).map(byte)).collect();
            assert!(!out.windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] < 4), "needs escaping");
            out
        }
    }

    /// Four references at most, numbered with 4 bits, 64x64; `order` writes how pictures
    /// are ordered.
    fn sps(gaps: bool, order: impl Fn(Writer) -> Writer) -> Vec<u8> {
        let w = Writer::default().u(8, 77).u(8, 0).u(8, 30).ue(0).ue(0);
        order(w).ue(4).u(1, gaps.into()).ue(3).ue(3).u(1, 1).u(1, 1).u(1, 0).u(1, 0).unit(0x67)
    }

    fn pps() -> Vec<u8> {
        let w = Writer::default().ue(0).ue(0).u(1, 0).u(1, 0).ue(0).ue(0).ue(0);
        w.u(1, 0).u(2, 0).se(0).se(0).se(0).u(3, 0).unit(0x68)
    }

    /// 0 for an order in 4 bits.
    fn in_bits(w: Writer) -> Writer {
        w.ue(0).ue(0)
    }

    struct Stream(Sequence, u64);

    impl Stream {
        fn new(sps: Vec<u8>) -> Stream {
            let mut s = Sequence::new();
            s.parameters(&sps).unwrap();
            s.parameters(&pps()).unwrap();
            Stream(s, 0)
        }

        fn next(&mut self, unit: Vec<u8>) -> Step {
            self.1 += 1;
            self.0.next(&unit, std::slice::from_ref(&(0..unit.len())), self.1 - 1).unwrap()
        }
    }

    /// An IDR picture, kept for long if `long`.
    fn start(long: bool) -> Vec<u8> {
        Writer::default().ue(0).ue(7).ue(0).u(4, 0).ue(0).u(4, 0).u(1, 0).u(1, long.into()).se(0).unit(0x65)
    }

    /// A P slice: number, order, entries, changes to its list, and what to forget.
    fn p(number: u32, order: u32, refs: u32, moves: &[(u32, u32)], marking: &[&[u32]]) -> Vec<u8> {
        let mut w = Writer::default().ue(0).ue(5).ue(0).u(4, number).u(4, order).u(1, 1).ue(refs - 1);
        w = w.u(1, u32::from(!moves.is_empty()));
        for &(kind, n) in moves {
            w = w.ue(kind).ue(n);
        }
        if !moves.is_empty() {
            w = w.ue(3);
        }
        w = w.u(1, u32::from(!marking.is_empty()));
        for n in marking.iter().flat_map(|m| m.iter()) {
            w = w.ue(*n);
        }
        if !marking.is_empty() {
            w = w.ue(0);
        }
        w.se(0).unit(0x61)
    }

    /// The pictures in a slice's first list.
    fn list(step: &Step) -> Vec<u64> {
        let p = step.picture.as_ref().unwrap();
        p.slices[0].lists[0].iter().map(|&i| p.kept[usize::from(i)].id).collect()
    }

    #[test]
    fn long_term_references_outlast_the_rest() {
        let mut s = Stream::new(sps(false, in_bits));
        s.next(start(true));
        for n in 1..6 {
            s.next(p(n, 2 * n, 1, &[], &[]));
        }
        // The newest first, the long-term one last. Asked for, it comes first.
        assert_eq!(list(&s.next(p(6, 12, 4, &[], &[]))), [5, 4, 3, 0]);
        assert_eq!(list(&s.next(p(7, 14, 4, &[(2, 0)], &[]))), [0, 6, 5, 4]);
        // Two frame numbers back, then one more.
        assert_eq!(list(&s.next(p(8, 0, 4, &[(0, 1), (0, 0)], &[]))), [6, 5, 7, 0]);
        // From then on 8 is kept for long, in place 1, and 0 forgotten.
        assert_eq!(list(&s.next(p(9, 2, 2, &[], &[&[3, 0, 1], &[2, 0]]))), [8, 7]);
        let step = s.next(p(10, 4, 4, &[], &[]));
        assert_eq!(list(&step), [9, 7, 6, 8]);
        let kept = step.picture.unwrap().kept;
        let mut kept: Vec<_> = kept.iter().map(|k| (k.id, k.long_term, k.number)).collect();
        kept.sort();
        assert_eq!(kept, [(6, false, 6), (7, false, 7), (8, true, 1), (9, false, 9)]);
        // No places for long any more.
        s.next(p(11, 6, 1, &[], &[&[4, 0]]));
        assert_eq!(list(&s.next(p(12, 8, 3, &[], &[]))), [11, 10, 9]);
    }

    #[test]
    fn forgetting_everything_counts_again_from_there() {
        let mut s = Stream::new(sps(false, in_bits));
        s.next(start(false));
        let mut shown = s.next(p(1, 4, 1, &[], &[])).show;
        let step = s.next(p(2, 8, 1, &[], &[&[5]]));
        // What came before is shown first, whatever comes after.
        shown.extend(step.show);
        assert_eq!(shown, [0, 1]);
        assert_eq!(step.picture.unwrap().order, [8, 8]);
        let next = s.next(p(1, 2, 2, &[], &[])).picture.unwrap();
        assert_eq!((next.order, next.missing), ([2, 2], 0));
        assert_eq!(next.kept.iter().map(|k| (k.id, k.order, k.number)).collect::<Vec<_>>(), [(2, [0, 0], 0)]);
        assert_eq!(s.0.finish(), [2, 3]);
    }

    #[test]
    fn the_order_can_come_in_cycles() {
        // Steps of 2 and 6, a picture nothing refers to 3 before its place.
        let cycle = |w: Writer| w.ue(1).u(1, 1).se(-3).se(1).ue(2).se(2).se(6);
        let mut s = Stream::new(sps(false, cycle));
        let slice = |number: u32, kind: u8| {
            let w = Writer::default().ue(0).ue(7).ue(0).u(4, number);
            match kind {
                0x65 => w.ue(0).u(2, 0).se(0).unit(kind),
                0x61 => w.u(1, 0).se(0).unit(kind),
                _ => w.se(0).unit(kind),
            }
        };
        let mut order = |number, kind| s.next(slice(number, kind)).picture.unwrap().order;
        assert_eq!(order(0, 0x65), [0, 1]);
        assert_eq!(order(1, 0x61), [2, 3]);
        assert_eq!(order(2, 0x61), [8, 9]);
        // The third would be at 10: this one, that nothing refers to, is before it.
        assert_eq!(order(3, 0x01), [5, 6]);
        assert_eq!(order(3, 0x61), [10, 11]);
        for n in 4..16 {
            order(n, 0x61);
        }
        // Counting on through the number's wrap: 8 cycles of 8.
        assert_eq!(order(0, 0x61), [64, 65]);
    }

    #[test]
    fn pictures_left_out_on_purpose_push_out_old_ones() {
        let mut s = Stream::new(sps(true, in_bits));
        s.next(start(false));
        s.next(p(1, 2, 1, &[], &[]));
        // 2 and 3 never come: they take two of the four places, and can't be used.
        let step = s.next(p(4, 8, 1, &[(0, 2)], &[]));
        assert_eq!((list(&step), step.picture.unwrap().missing), (vec![1], 0));
        let step = s.next(p(5, 10, 1, &[], &[]));
        let kept: Vec<u64> = step.picture.unwrap().kept.iter().map(|k| k.id).collect();
        assert_eq!(kept, [1, 2], "the first is out");
    }

    #[test]
    fn what_isnt_handled_says_so() {
        let mut s = Stream::new(sps(false, in_bits));
        let mut next = |unit: Vec<u8>| {
            let whole = 0..unit.len();
            s.0.next(&unit, std::slice::from_ref(&whole), 9).map(|step| step.picture.is_some())
        };
        // Nothing to start from yet, which is no error.
        assert_eq!(next(p(1, 2, 1, &[], &[])), Ok(false));
        assert_eq!(next(start(false)), Ok(true));
        assert!(matches!(next(vec![0x62, 0x88]), Err(Error::Unsupported(_))), "data partitions");
        let switching = Writer::default().ue(0).ue(3).ue(0).unit(0x61);
        assert!(matches!(next(switching), Err(Error::Unsupported(_))));
        let second = Writer::default().ue(5).ue(7).ue(0).u(4, 1).u(4, 2).u(1, 0).se(0).unit(0x61);
        assert_eq!(next(second), Err(Error::Bad("a picture without its first slice")));
    }
}
