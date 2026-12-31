//! Which of a stateless decoder's buffers holds which picture, when each picture can be
//! shown, and when its buffer can be written over.
//!
//! The decoder leaves all of this to whoever drives it. A buffer is filled again only
//! once nothing needs the picture in it: no picture still to be decoded refers to it, it
//! has been shown if it's to be, and whoever showed it has given it back.

use std::collections::VecDeque;

#[derive(Debug)]
struct Picture {
    /// Given out in the order they're decoded in.
    id: u64,
    /// The caller's stamp for it.
    stamp: u64,
    buffer: Option<u32>,
    /// It couldn't be decoded: not to be shown.
    failed: bool,
    /// While the caller has it: which it was, counting those given out.
    given: Option<u64>,
    /// Once the stream doesn't refer to it any more: the last picture that could.
    last_use: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Pictures {
    pictures: Vec<Picture>,
    /// Those to be shown next, in order.
    show: VecDeque<u64>,
    last_fed: Option<u64>,
    /// Pictures given out to be shown so far.
    given: u64,
}

impl Pictures {
    /// A picture went into the decoder, or only its order was learned (`decoding`
    /// false). `show` are those it's now the turn of, and `needs` says whether the
    /// stream still needs one.
    pub fn fed(&mut self, id: u64, stamp: u64, decoding: bool, show: &[u64], needs: impl Fn(u64) -> bool) {
        // This one doesn't refer to what it let go of.
        self.let_go(needs);
        if decoding {
            self.add(id, stamp);
        }
        self.show.extend(show);
    }

    /// As [`Pictures::fed`], for a stream whose pictures may refer to ones they then let go
    /// of. H.264's do; H.265's let go of them first.
    pub fn fed_using(
        &mut self,
        id: u64,
        stamp: u64,
        decoding: bool,
        show: &[u64],
        needs: impl Fn(u64) -> bool,
    ) {
        if decoding {
            self.add(id, stamp);
        }
        self.let_go(needs);
        self.show.extend(show);
    }

    fn add(&mut self, id: u64, stamp: u64) {
        self.pictures.push(Picture { id, stamp, buffer: None, failed: false, given: None, last_use: None });
        self.last_fed = Some(id);
    }

    fn let_go(&mut self, needs: impl Fn(u64) -> bool) {
        for p in self.pictures.iter_mut().filter(|p| p.last_use.is_none() && !needs(p.id)) {
            p.last_use = self.last_fed;
        }
    }

    /// The stream is over, `show` being the last to show.
    pub fn end(&mut self, show: &[u64]) {
        self.let_go(|_| false);
        self.show.extend(show);
    }

    /// The decoder finished picture `id`, in `buffer`.
    pub fn decoded(&mut self, id: u64, buffer: u32, failed: bool) {
        match self.pictures.iter_mut().find(|p| p.id == id) {
            Some(p) => (p.buffer, p.failed) = (Some(buffer), failed),
            // From before a seek: let its buffer be used again.
            None => self.pictures.push(Picture {
                id,
                stamp: 0,
                buffer: Some(buffer),
                failed: true,
                given: None,
                last_use: Some(0),
            }),
        }
    }

    /// Pictures the decoder has still to finish.
    pub fn in_decoder(&self) -> usize {
        self.pictures.iter().filter(|p| p.buffer.is_none()).count()
    }

    /// The next picture to show, if it's decoded: its buffer and stamp. The caller has it
    /// until [`Pictures::returned`].
    pub fn next_to_show(&mut self) -> Option<(u32, u64)> {
        while let Some(&id) = self.show.front() {
            let found = self.pictures.iter_mut().find(|p| p.id == id);
            if let Some(p) = found.filter(|p| !p.failed) {
                let buffer = p.buffer?;
                p.given = Some(self.given);
                self.given += 1;
                self.show.pop_front();
                return Some((buffer, p.stamp));
            }
            self.show.pop_front();
        }
        None
    }

    /// Whether any is still to be shown.
    pub fn waiting(&self) -> bool {
        !self.show.is_empty()
    }

    /// The caller is done with the picture in `buffer`.
    pub fn returned(&mut self, buffer: u32) {
        if let Some(p) = self.pictures.iter_mut().find(|p| p.buffer == Some(buffer)) {
            p.given = None;
        }
    }

    /// The buffers nothing needs any more, to give back to the decoder.
    pub fn free(&mut self) -> Vec<u32> {
        // Everything before this one is decoded.
        let first_in = self.pictures.iter().filter(|p| p.buffer.is_none()).map(|p| p.id).min();
        let mut out = Vec::new();
        let show = &self.show;
        self.pictures.retain(|p| {
            let unused = p.last_use.is_some_and(|last| first_in.is_none_or(|first| last < first));
            let done = p.buffer.filter(|_| unused && p.given.is_none() && !show.contains(&p.id));
            out.extend(done);
            done.is_none()
        });
        out
    }

    /// Nothing more is to be shown, and nothing more fed. Pictures still in the decoder
    /// keep those they may refer to until they're done.
    pub fn abandon(&mut self) {
        self.show.clear();
        self.let_go(|_| false);
    }

    /// The caller won't give anything back any more: count what it holds as returned, but
    /// for what may be seen. That's the two it was given first (on the screen, and about
    /// to be) and the last one, which it would go to next, passing over those between.
    pub fn take_back(&mut self) {
        let mut held: Vec<_> = self.pictures.iter().filter_map(|p| p.given.zip(p.buffer)).collect();
        held.sort_unstable();
        held.pop();
        for (_, buffer) in held.into_iter().skip(2) {
            self.returned(buffer);
        }
    }

    /// Forget the stream so far (a seek, the decoder stopped). Only the pictures the
    /// caller has stay, until they're returned. The buffers of the rest are free.
    pub fn restart(&mut self) {
        self.show.clear();
        self.last_fed = None;
        self.pictures.retain_mut(|p| {
            p.last_use = Some(0);
            p.given.is_some()
        });
    }

    /// Whether the caller has `buffer`.
    pub fn is_out(&self, buffer: u32) -> bool {
        self.pictures.iter().any(|p| p.given.is_some() && p.buffer == Some(buffer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A decoder that takes pictures in order and fills free buffers in turn, as the
    /// driver does, and a caller that holds the last `held` pictures it was given.
    /// Checks that each picture's references are still where they were decoded.
    ///
    /// With `leave`, the caller goes once that many are fed, keeping what it holds, and
    /// what's in the decoder must still get done.
    fn play(name: &str, extra: usize, held: usize, queue: usize, leave: Option<usize>) {
        let path = format!("{}/../hevc/tests/clips/{name}", env!("CARGO_MANIFEST_DIR"));
        let data = std::fs::read(format!("{path}.h265")).unwrap();
        let frames = std::fs::read_to_string(format!("{path}.frames")).unwrap();
        let expected: Vec<u64> = frames.lines().map(|l| l.parse().unwrap()).collect();
        let units = hevc::nal::pictures(&data);
        let mut stream = hevc::Sequence::new();
        for u in &units[0] {
            stream.parameters(&data[u.clone()]).unwrap();
        }
        let buffers = usize::from(stream.sps().unwrap().max_kept) + extra + held;

        let mut p = Pictures::default();
        let mut free: VecDeque<u32> = (0..buffers as u32).collect();
        let mut holds: Vec<Option<u64>> = vec![None; buffers];
        let mut inside: VecDeque<(u64, Vec<u64>)> = VecDeque::new();
        let mut caller: VecDeque<u32> = VecDeque::new();
        let (mut shown, mut fed, mut ended) = (Vec::new(), 0, false);
        let stop = leave.unwrap_or(units.len());
        for _ in 0..expected.len() * 8 {
            while inside.len() < queue && fed < stop {
                let step = stream.next(&data, &units[fed], fed as u64).unwrap();
                let picture = step.picture.unwrap();
                p.fed(fed as u64, fed as u64 + 100, true, &step.show, |id| stream.needs(id));
                inside.push_back((picture.id, picture.kept.iter().map(|k| k.id).collect()));
                fed += 1;
            }
            if fed == stop && !ended {
                ended = true;
                if leave.is_some() { p.abandon() } else { p.end(&stream.finish()) }
            }
            if let Some(buffer) = free.front().copied().filter(|_| !inside.is_empty()) {
                let (id, kept) = inside.pop_front().unwrap();
                free.pop_front();
                holds[buffer as usize] = Some(id);
                for k in kept {
                    assert!(holds.contains(&Some(k)), "{name}: {k}, kept for {id}, was written over");
                }
                p.decoded(id, buffer, false);
            }
            while let Some((buffer, stamp)) = p.next_to_show() {
                assert_eq!(holds[buffer as usize], Some(stamp - 100));
                shown.push(stamp - 100);
                caller.push_back(buffer);
                if caller.len() > held {
                    p.returned(caller.pop_front().unwrap());
                }
            }
            for buffer in p.free() {
                assert!(!free.contains(&buffer) && !caller.contains(&buffer));
                free.push_back(buffer);
            }
        }
        assert!(!p.waiting() && p.in_decoder() == 0, "{name}, left at {leave:?}: {} stuck", inside.len());
        if leave.is_none() {
            assert_eq!(shown, expected, "{name}, {extra} spare, {held} held, {queue} queued");
        }
    }

    #[test]
    fn plays_whole_clips_without_running_out_or_writing_over() {
        for name in ["pyramid", "ten-slices", "layers", "odd", "apple"] {
            for (extra, held, queue) in [(0, 0, 1), (1, 1, 1), (1, 2, 4), (3, 3, 4)] {
                play(name, extra, held, queue, None);
            }
        }
    }

    #[test]
    fn what_is_in_the_decoder_gets_done_wherever_the_caller_leaves() {
        for name in ["pyramid", "ten-slices", "layers"] {
            for leave in 1..24 {
                // As videod has it: four spare, a few of them on the screen.
                play(name, 1, 3, 3, Some(leave));
            }
        }
    }

    /// The caller is stuck (the compositor busy with something slow) and holds on to all
    /// it's given, until the decoder has nowhere left to write. Then the video is closed.
    #[test]
    fn a_caller_that_gives_nothing_back_does_not_leave_the_decoder_stuck() {
        for name in ["pyramid", "ten-slices", "layers"] {
            let path = format!("{}/../hevc/tests/clips/{name}.h265", env!("CARGO_MANIFEST_DIR"));
            let data = std::fs::read(path).unwrap();
            let units = hevc::nal::pictures(&data);
            for smooth in 0..12 {
                let mut stream = hevc::Sequence::new();
                for u in &units[0] {
                    stream.parameters(&data[u.clone()]).unwrap();
                }
                // As videod has it: one more than the stream needs, and four spare.
                let buffers = u32::from(stream.sps().unwrap().max_kept) + 5;
                let mut p = Pictures::default();
                let mut free: VecDeque<u32> = (0..buffers).collect();
                let mut inside = VecDeque::new();
                let mut caller = VecDeque::new();
                let mut fed = 0;
                for turn in 0..60 {
                    while inside.len() < 3 && fed < units.len() {
                        let step = stream.next(&data, &units[fed], fed as u64).unwrap();
                        p.fed(fed as u64, 0, true, &step.show, |id| stream.needs(id));
                        inside.push_back(fed as u64);
                        fed += 1;
                    }
                    if !inside.is_empty()
                        && let Some(buffer) = free.pop_front()
                    {
                        p.decoded(inside.pop_front().unwrap(), buffer, false);
                    }
                    while let Some((buffer, _)) = p.next_to_show() {
                        caller.push_back(buffer);
                        if turn < smooth && caller.len() > 2 {
                            p.returned(caller.pop_front().unwrap());
                        }
                    }
                    free.extend(p.free());
                }
                assert!(free.is_empty() && !inside.is_empty(), "{name}: it should be stuck");
                p.abandon();
                assert!(p.free().is_empty(), "{name}: nothing came free by itself");
                p.take_back();
                for _ in 0..3 {
                    for buffer in p.free() {
                        // What may be on the screen, and what will be next, are left alone.
                        assert!(![caller[0], caller[1], caller[caller.len() - 1]].contains(&buffer));
                        free.push_back(buffer);
                    }
                    if !inside.is_empty()
                        && let Some(buffer) = free.pop_front()
                    {
                        p.decoded(inside.pop_front().unwrap(), buffer, false);
                    }
                }
                assert!(inside.is_empty(), "{name}, stuck after {smooth}: {} left", inside.len());
            }
        }
    }

    #[test]
    fn one_that_failed_is_skipped() {
        let mut p = Pictures::default();
        p.fed(1, 10, true, &[1], |_| true);
        p.fed(2, 20, true, &[2], |_| true);
        p.decoded(1, 0, true);
        assert_eq!(p.next_to_show(), None);
        p.decoded(2, 1, false);
        assert_eq!(p.next_to_show(), Some((1, 20)));
        p.end(&[]);
        assert_eq!(p.free(), [0]);
        p.returned(1);
        assert_eq!(p.free(), [1]);
    }

    #[test]
    fn a_seek_keeps_only_what_the_caller_has() {
        let mut p = Pictures::default();
        for i in 1..4 {
            p.fed(i, i, true, &[i], |_| true);
        }
        p.decoded(1, 0, false);
        p.decoded(2, 1, false);
        assert_eq!(p.next_to_show(), Some((0, 1)));
        p.restart();
        assert_eq!((p.is_out(0), p.is_out(1), p.next_to_show()), (true, false, None));
        assert!(p.free().is_empty());
        p.returned(0);
        assert_eq!(p.free(), [0]);
        // One from before that turns up late.
        p.decoded(3, 2, false);
        assert_eq!((p.next_to_show(), p.free()), (None, vec![2]));
    }
}
