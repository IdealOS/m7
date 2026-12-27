# Threads in the HTML renderer: what pays on the Pi 4

The research step in [#480](https://github.com/moxonhq/moxon-os/issues/480), after M3. Each candidate was built as a prototype behind `html-bench --threads N`, and timed on the Pi 4 against the single-threaded code it would replace. Run it with `tools/pi-html-bench HOST --threads 3`; `--trace` adds the time in each traced step.

**In short:** one candidate pays, measuring a new page's words on threads, which cuts a word-heavy email's first layout by up to half. Build it. Drop the other three. The trace also showed that normalize's cascade, not anything a thread could overlap, is where normalizing spends its time.

Measured 2026-12-19 on the Pi 4 (Cortex-A72, 4 cores), main at 6f60eb45 with simplehtml c0f8a1a, 3 threads, median of 7 runs, in ms. The full report is `image/output/reports/html-bench-192.168.86.51-20261219-204826.md` in a checkout that ran it (the corpus is fixtures/html).

## 1. Measuring words on threads, on first load: build it

A cold layout shapes every word it hasn't seen, one at a time, on the compositor's main thread. On ad-03, 23 of the 29 ms are shaping its 730 words. The prototype lists a page's words first, shapes them on 3 threads (each with its own glyphon `FontSystem` and a cache of its own, merged after), then lays the page out with them all measured.

| page | words | layout cold | shaping, 1 thread | shaping, 3 threads | layout after | cold, words first |
|---|---:|---:|---:|---:|---:|---:|
| ad-03 | 730 | 28.86 | 23.27 | 8.82 | 5.59 | **14.41** (−50%) |
| ad-04 | 445 | 17.11 | 13.88 | 5.66 | 3.23 | **8.89** (−48%) |
| statement | 644 | 16.37 | 11.44 | 4.09 | 4.93 | **9.02** (−45%) |
| ad-07 | 304 | 11.19 | 8.88 | 3.90 | 2.31 | **6.21** (−45%) |
| mixed | 147 | 13.29 | 12.34 | 8.37 | 0.95 | **9.32** (−30%) |
| stories-400 | 430 | 26.77 | 8.33 | 2.83 | 18.44 | **21.27** (−21%) |
| newsletter | 32 | 1.56 | 0.45 | 0.77 | 1.11 | 1.88 (+21%) |

*Shaping, 1 thread* is the cold layout less the layout after. *Cold, words first* is shaping on 3 threads plus the layout after, so it assumes the words are listed for free.

- On every page but the smallest, the first layout is 7–50% faster, and 30–50% on most advertising mail. On pages of more than about 100 words, three threads shape 1.5–2.9× faster than one. `mixed` gains least, because its words in other scripts fall to one thread.
- A small page loses: starting the three threads costs about half a millisecond on the Pi, more than shaping 32 words. Measure on threads only when a page has more than about 100 unmeasured words.
- **Listing the words must be cheap.** The prototype found them with a whole layout, which on stories-400 took 18.7 ms and wiped out the gain. simplehtml now has `layout::words(doc, view)` (moxonhq/simplehtml#28), one pass over the text that lists 99% of the words layout measures.
- Cost: 3 more `FontSystem`s take 0.7 ms to make (the fonts are shared static data) and about 10 MB of shaping caches once used (peak 69 → 79 MB).

Built in [#1038](https://github.com/moxonhq/moxon-os/issues/1038).

## 2. Laying out on a worker thread: drop it

The idea was to keep drawing the last layout while a worker lays out the new width. After M3, the live resize layout is too small to be worth moving: at most 1.4 ms on any page (ad-01), and under 0.4 ms on all but five pages. Drawing a screenful costs 3–10 ms. Sending the page to a worker and getting it back adds about 0.05 ms, so a worker would take at most 1.4 ms off a resize frame. In exchange, the compositor would have to keep a second font system and word cache in step, and show frames a width behind.

| page | live, main thread | live, on a worker (round trip) | draw |
|---|---:|---:|---:|
| ad-01 | 1.42 | 1.24 | 6.50 |
| ad-03 | 1.07 | 1.15 | 8.10 |
| stories-400 | 0.07 | 0.12 | 9.54 |
| statement | 0.29 | 0.36 | 9.70 |

Look at it again only if live layout grows past a few ms. Drawing, not layout, now sets the frame time.

## 3. Normalizing feed items in parallel: drop it for now

Normalizing all 17 HTML pages as one batch takes 297 ms in turn and 200 ms on 3 threads (1.48×). One page, stories-400 (172 ms), sets the floor. Items of similar size would scale closer to 3×. But Feeds normalizes in its sandboxed `feed-worker` in the background, so threads would only make a refresh finish sooner, while competing with the compositor for the Pi's four cores. A faster cascade (below) helps every item, and Mail too.

## 4. Overlapping HTML parsing, CSS parsing and the cascade: drop it

From the spans (`--trace`), one normalize on the Pi spends its time like this:

| page | normalize | parse HTML | style sheets | cascade | finish |
|---|---:|---:|---:|---:|---:|
| stories-400 | 173.52 | 13.92 | 0.47 | 153.54 (88%) | 4.22 |
| statement | 44.50 | 4.93 | 0.12 | 37.43 (84%) | 0.91 |
| marketing | 19.42 | 2.84 | 0.05 | 15.66 (81%) | 0.31 |
| newsletter | 4.76 | 0.56 | 0.10 | 3.93 (83%) | 0.09 |

Parsing the style sheets never takes more than 0.5 ms, so overlapping it with HTML parsing could save at most that, about 1%. The cascade needs both finished, and can't start any sooner.

**The finding instead:** the cascade is 80–88% of normalizing every page. On stories-400 it's 154 ms, and the Feeds budget is 20 ms an item. Making it faster on one thread is filed as [#1039](https://github.com/moxonhq/moxon-os/issues/1039).
