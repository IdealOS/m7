# Pi 4: the Reader's pages, timed

**Status:** run 2026-12-20, 1:58–2:10 am PT, on the Pi 4 (2 GB, 192.168.86.51,
3440x1440 display), under an exclusive lease. Issue
[#66](https://github.com/moxonhq/moxon-os/issues/66).

## Question

PDF support was built and tested on computers (Spike H, [spikes.md](spikes.md)),
whose numbers came from a 2-core Xeon with a guess of "4–8× slower per core" for
the Pi. How does the Reader do on the Pi itself: how long a page takes to draw as
you scroll and as you zoom, how long the heaviest page in the corpus takes, and how
much memory 16 page surfaces (pdfd's limit per document) cost?

## Setup

- main at 0dd8a103 (with #65's Find). `tools/deploy-one` pushed main's `dbd`,
  `pdfd`, `pdf-worker` and `osctl`; the Reader was built with
  `tools/build-app.ts` and installed with `osctl app install`.
- Three PDFs from Spike H's corpus (`tools/spike-pdf-corpus`), added as
  `Document`s with `osctl db put-blob` and `osctl db create` (the Pi's importd
  takes no folders): `tracemonkey.pdf` (a 14-page paper), `freeculture.pdf` (a
  352-page book) and `22060_A1_01_Plans.pdf` (an A3 vector plan, one page).
- Timed with `osctl pdf render DOC PAGES --width W[,W2...] [--hold S]`, extended in
  this PR. It opens a document once and attaches its pages in turn, the way the
  compositor does for the Reader. Each time runs from asking for a page to its
  first frame, so it includes the bus and shared memory. A further width resizes
  the same surface, which is what Zoom In and Zoom Out do. `--hold` keeps every
  page attached for a while, so `/proc` can be read.
- Widths are the Reader's own zoom steps for a US Letter page (612 pt × 96/72):
  816 px at 100%, then 1020, 1224, 1632 and 2448 (125–300%). The display runs at
  scale 1, so the Reader at 100% draws pages 816 px wide (checked on screen).
- The CPU governor was `ondemand`. The rest of the session ran as usual (widgets,
  assistant), with no window open on screen.

## Scrolling

Pages drawn one after another at 100%, each the first time it was asked for:

| Document | Pages | Median ms | Slowest ms |
| --- | --- | --- | --- |
| tracemonkey (paper, 816x1056) | 1–14 | 155 | 334 (page 11) |
| freeculture (book, 816x1224) | 1–40 | 96 | 306 (page 1) |
| freeculture | 200–215 | 107 | 154 |

Opening a document took 22–41 ms (once, 185 ms), and it happens once per window.
Scrolling back to a page drawn earlier in the same window took **16–34 ms**, served
from pdfd's cache of drawn pages. A new window (a new `open`) starts with an empty
cache: drawing tracemonkey a second time took as long as the first.

On the Xeon the same paper drew in 30 ms (p50, at 1,000 px), so a Pi 4 core is
about **5× slower**, in the middle of the 4–8× guess. A paper page at 100% is ready
in about a sixth of a second, and a page of plain text in about a tenth. That's
fast enough for reading, but too slow to keep up with a fling: the vlist asks for
each page as it comes into view, and pdfd draws one page at a time per document.

## Zooming

Pages 1, 5 and 9 of tracemonkey, resized through the zoom steps. Each row is the
median of the three pages:

| Zoom | Width | ms |
| --- | --- | --- |
| 100% | 816 | 158 |
| 125% | 1020 | 171 |
| 150% | 1224 | 212 |
| 200% | 1632 | 351 |
| 300% | 2448 | 738 |

Time grows with the page's area once it's past about 150%. Zooming back to a size
drawn before in the same window took about 100 ms (the cache), but going back to
100% after 200% redrew the page (128 ms). The cache keeps each size, so it only
helps when the size is the same.

## The architectural plan

`22060_A1_01_Plans.pdf` is the heaviest page in the corpus (533 ms on the Xeon at
1,000 px):

| Width | ms (runs) |
| --- | --- |
| 850 (fits the window) | 3,011; 2,923; 2,635; 2,491 |
| 1920 | 3,448; 3,433; 4,552; 3,631; 3,789; 3,848 |
| 3840 (clamped to 4096 tall) | 5,047 |
| 1920 again, same window | 94–103 (cached) |

So it takes **2.5–3 s at the Reader's size and 3.4–4.6 s at 1920 px**, a little
under the 4.5–6 s expected and well inside pdf-worker's 20 s limit per page. Most
of that time goes on the page's vector paths, whatever its size: going from 850
to 1920 px (5× the pixels) adds only about 30%. The Reader has no sign that a page
is still being drawn (none in `apps/reader/src`; not looked at on screen), so for
those seconds the page is blank.

## Memory with 16 page surfaces

16 pages of freeculture kept attached at once (`--hold`), then read from
`/proc/PID/smaps_rollup` and `/proc/meminfo`:

| | Idle | 16 pages at 100% | 16 pages at 200% | After closing |
| --- | --- | --- | --- | --- |
| pdfd RSS | 3 MB | 97 MB | 97 MB | 53 MB |
| pdf-worker RSS | (none) | 14 MB | 15 MB | (gone) |
| Shared memory (`Shmem`) | 64 MB | 126 MB | 314 MB | 64 MB |
| `MemAvailable` | 1,102 MB | 921 MB | 619 MB | 867 MB |

- The surfaces are shared memory, 4 bytes a pixel: 16 × 816×1224 is 62 MB and
  16 × 1632×2447 is 250 MB. pdfd allows 256 MB of buffers in all
  (`--buffers-mb`), so 16 pages at 200% use all of it. A second document, or a
  wider page, at that zoom gets `limit_exceeded`.
- pdfd's own 97 MB is mostly its cache of drawn pages (64 MB, kept for scrolling
  back). After every document closed, pdfd still held 53 MB: the
  allocator keeping freed memory, since fixed (see "Memory after closing").
- The 17th page of a document is refused (`limit_exceeded: 16 pages of this
  document are attached already`), as designed.
- This was measured without the compositor. With the Reader on screen, each page
  shown is also a GPU texture, which this doesn't count. On this 2 GB Pi, 16 pages
  at 200% take about half of what was available.

A Reader window (1,000 px tall) shows one or two pages at 100% and a handful zoomed
out, so in normal use it stays well under 16. The 16-page limit and the 256 MB budget only matter when
zoomed out a long way, or with several documents open.

## Memory after closing

Measured on 2026-12-21 for [#1081](https://github.com/moxonhq/moxon-os/issues/1081). glibc
raises the size it maps buffers from once it has freed one, then takes later pages
from heaps that can't always give them back. pdfd now sets that size
(`crates/pdfd/src/malloc.rs`). Its own memory (`RssAnon`) with
`naturalistic-programming.pdf`, two runs each, pdfd restarted before every run:

| | Pages held, before | after | 5 s after closing, before | after |
| --- | --- | --- | --- | --- |
| Pages 1–3 through six zoom steps | 113, 111 MB | 66, 66 MB | 45, 43 MB | 2, 2 MB |
| Pages 1–9 at 1632 px | 74, 73 MB | 60, 62 MB | 18, 17 MB | 2, 4 MB |

"Before" is the pdfd that was on the Pi, whose commit wasn't checked. Median draw
times were within 5% either way. It's a different document from the 53 MB above, so
compare the columns here, not with that figure.

## The Reader on the Pi

The Reader opened tracemonkey on the Pi's display at 100%, with the toolbar (Print,
Find, Details, the page box). Scrolling it by hand wasn't tried: this session's
compositor doesn't take injected input (`--inject`), and timings were taken with
`osctl` instead.

## What's left on the Pi

- main's `dbd`, `pdfd`, `pdf-worker` and `osctl` (0dd8a103 plus this PR's osctl) in
  `/opt/idealos/bin`, with the previous ones kept as `*.prev`, and main's Reader in
  `/opt/idealos/apps/reader`.
- The three test `Document`s are deleted. Their blobs (9.9 MB, no references) are
  still in dbd's blob store until dbd clears unreferenced blobs.
- `/data/claude-pdf-66-pi-timings` is removed. `/data/session.conf` wasn't
  touched.
- `/data` was already 96% full before this (419 MB free; 398 MB after).

## Follow-ups worth considering

- A sign that a slow page is being drawn (the plan's page stays blank for about 3 s).
  Done: [#1078](https://github.com/moxonhq/moxon-os/issues/1078).
- Drawing ahead: the next page while the reader is on this one, on a second
  worker or the second core, since a paper page takes about 155 ms.
- Whether pdfd's cache should drop a document's pages when it closes, since a new
  window can't use them.
