# Pi 4: what web pages take in memory

**Status:** measured on 2026-12-30 on the 2 GB Raspberry Pi 4, before any change to
save memory. This is phase 0 of the low-memory browser plan: later phases are
compared with these numbers. Blocking adverts and trackers came next, and has
[a section of its own](#with-adverts-and-trackers-blocked); the rest is without it.

## In short

- **13 of 20 pages hold 350 MB or less** 15 seconds after loading in Web (Servo).
  The other seven are the five with adverts, The Guardian and Google Docs.
- **The three heaviest never settle.** Independent, The Verge and The Guardian go on
  growing, and pass the 750 MB at which browser-host exits 30 to 46 seconds after
  they are opened.
- **JavaScript is what fills them**, in 65 to 121 threads: Servo gives each site that
  a page has frames from a script thread and a JavaScript heap of its own, and
  adverts bring dozens of such frames.
- **The GPU holds 40 to 183 MB more for a page**, which resident memory, the 500 MB budget
  and the 750 MB exit all leave out. In the bench it's still held after the page closes.
  Counting it, 9 of the 20 pages are within 350 MB.
- **Four of the must-work sites don't fit at once.** Wikipedia, DuckDuckGo, GitHub and Google Docs open
  together passed the 750 MB limit, with 522 MB more on the GPU and 174 MB left in
  the system.
- **Web Lite holds 21 to 28 MB** in its own processes for any page, but the pictures
  of one page added 230 MB to the compositor, which kept them after the page closed.

## The desktop with no browser

`MemTotal` is 1,841 MB. With the desktop up, Mail, Settings and Activity Monitor
closed, and only the Widgets and Assistant apps running, `MemAvailable` was
**1,145 MB**, with 37 MB swapped out. With those three apps open it was 1,039 MB.

| Process | Resident (MB) |
| --- | --: |
| compositor | 63 |
| chatd-matrix | 54 |
| dbd | 40 |
| maild | 26 |
| Each other service and app | 20 or less |
| browser-host, no page open | 8, and 4 swapped out |

## Web, page by page

`browser-host --bench` with each page in a process of its own, at 1280x800. Two
runs, in MB; one number where they agreed. "Settled" is 15 seconds after the load,
"peak" is the most by the end of scrolling (`VmHWM`), and "closed" is what's left
2 seconds after the page closes and freed memory is handed back. The last column
is a third run, settled for 60 seconds, for the pages that had one.

| Page | Settled | Peak | GPU | Closed | Threads | After 60 s |
| --- | --: | --: | --: | --: | --: | --: |
| article | 108, 117 | 112, 119 | 88 | 89, 90 | 38 |  |
| gnu | 107, 111 | 109, 113 | 109 | 89, 91 | 38 |  |
| danluu | 96, 97 | 98, 99 | 40 | 89, 91 | 39 |  |
| cnn-lite | 102, 100 | 104, 102 | 45 | 92, 90 | 38 |  |
| rfc9110 | 306, 301 | 320, 316 | 58 | 112, 108 | 38 |  |
| arstechnica | 537, 574 | 584, 581 | 83, 85 | 154 | 42 | 578 |
| theverge | 497, 509 | 570, 563 | 155 | 220, 491 | 65, 68 | over 750 at 42 s |
| cnn | 430, 440 | 436, 445 | 125, 126 | 162, 430 | 39 | 495 |
| independent | 589, 538 | 644, 614 | 78 | 325, 202 | 96, 92 | over 750 at 30 s |
| slate | 459, 440 | 472, 473 | 103, 84 | 364, 361 | 74 | 593 |
| todomvc | 117 | 117 | 86 | 96, 94 | 39 |  |
| excalidraw | 184, 189 | 210 | 96 | 104, 106 | 46 |  |
| openstreetmap | 156, 155 | 204, 209 | 156, 183 | 111, 112 | 40 |  |
| desmos | 225, 223 | 243, 239 | 131 | 121, 113 | 44 |  |
| jspaint | 285, 280 | 345, 336 | 122, 119 | 121, 119 | 46 | 316 |
| wikipedia | 249, 241 | 250, 245 | 115, 114 | 117, 115 | 38 | 250 |
| guardian | 611, 627 | 656, 669 | 90 | 503, 392 | 117, 121 | over 750 at 46 s |
| github | 203, 204 | 207, 208 | 103, 104 | 115, 116 | 38 | 216 |
| duckduckgo | 221, 218 | 235, 233 | 127, 130 | 122, 127 | 39 | 219 |
| google-docs | 448, 438 | 449, 439 | 166 | 157, 160 | 43 | 455 |

"Closed" was read with the page's GPU context still held by the bench. A later run of
four pages let that go first: they kept 10 to 14 MB less resident, and all of their GPU
memory. That was the graphics driver's doing, and is
[put right since](#the-gpus-memory-counted-and-given-back).

Before a page opens, Servo holds 31 MB. No page had memory swapped out when opened
alone. The addresses are in
[`tools/web-memory-pages.txt`](https://github.com/moxonhq/moxon-os/blob/main/tools/web-memory-pages.txt):
the first five are static, then five with adverts, five web apps, and the five
sites that must work.

Every page drew, by the picture the bench takes of each, with these faults: jspaint
says it has no WebGL, CNN is behind its terms notice, and some icons are black
squares. Google Docs ran with Servo's experimental web features on (without WebGL 2
and WebGPU), and shows a short public sample document, not a long one.

## Four pages at once

Wikipedia, DuckDuckGo, GitHub and Google Docs, live, opened one after another in one
process, each hidden as the next opened. All had the experimental features on.

| Open | Resident (MB) | GPU (MB) | Available in the system (MB) |
| --- | --: | --: | --: |
| Wikipedia | 255 | 112 | 867 |
| and DuckDuckGo | 377 | 218 | 602 |
| and GitHub | 530 | 378 | 400 |
| and Google Docs, 12 s in | 661, and 112 swapped out | 522 | 174 |

The fourth passed the limit (772 MB held) and the bench stopped it there. At most
226 MB was swapped out in the whole system, of the 512 MB there is. Zram packs well:
after the run it held 110 MB in 29 MB.

## The largest consumers

For the three heaviest pages, as they passed the limit. Servo reports sizes by kind;
its own figure for JavaScript's `malloc` memory is left out, because it came to more
than the whole process has. Overlaps between rows are possible.

| | The Verge (783 MB) | The Guardian (782 MB) |
| --- | --: | --: |
| Heap (`malloc`), but for the page's nodes and layout; mostly JavaScript | about 460 | about 410 |
| JavaScript's own heap (`gc-heap`, used) | 136 | 121 |
| Decoded images (Servo's cache, and WebRender's) | 99 | 106 |
| browser-host's program code | 70 | 61 |
| Compiled scripts (`js/non-heap`) | 38 | 52 |
| *Page nodes and layout* | *48* | *94* |
| *HTTP cache* | *38* | *21* |

Independent (778 MB) has no such split: with 116 threads busy, Servo hadn't
answered after 40 seconds. By mapping, it had 471 MB in anonymous maps, 442 MB in the heap
and 35 MB of program code.

## Web Lite

`tools/pi-weblite` on the same pages, live. Its app held 13 MB on every page and
weblited 8 to 15 MB. The worker had exited by the time it was read. What varies is
the compositor, which has the laid-out page and its pictures:

| Page | Compositor before | With the page | After closing it |
| --- | --: | --: | --: |
| gnu (the first) | 49 | 67 | 67 |
| rfc9110 | 68 | 107 | 73 |
| arstechnica | 73 | 95 | 90 |
| theverge | 90 | 321 | 321 |
| wikipedia | 107 | 118 | 118 |

The other pages added 6 MB or less, or came while older pictures were being let go. After
The Verge the compositor stayed at 286 to 321 MB for three more pages, then fell to 132 MB.
It locks its memory, so none of that can be swapped out. These numbers say what a page
costs, not whether it can be read: Web Lite runs no script, and pages that need it
(the web apps, Google Docs) showed little or nothing of themselves.

## The budget, with measured numbers

The plan's estimate for one page beside what was measured, settled, in MB:

| Component | Estimate | Wikipedia | Google Docs | The Verge, at the limit |
| --- | --: | --: | --: | --: |
| Engine: 31 idle, about 95 with a page of little but text | 40 | 95 | 95 | 95 |
| JavaScript | 150 | 15 | 154 | up to 640 |
| Nodes, style and layout | 50 | 53 | 13 | 48 |
| Decoded images | 40 | 6 | 86 | 99 |
| Slack and the rest | 40 | 72 | 90 | not known |
| **Resident** | **320** | **241** | **438** | **783** |
| Graphics, on the GPU and not resident | 30 | 115 | 166 | 123 |

The estimate for the engine was less than half of what it takes, and the one for
graphics a quarter or less. Those for the page itself hold on pages without adverts.

## With adverts and trackers blocked

Web and Web Lite don't fetch from a list of advert and tracker domains
(`crates/webfilter`), unless Settings > Web says to. The same recordings, in MB,
15 seconds after loading; both columns are from one build, minutes apart:

| Page | With adverts | Blocked | Threads | Requests blocked |
| --- | --: | --: | --: | --: |
| arstechnica | 574 | 206 | 42 to 40 | 8 |
| independent | 586 | 268 | 90 to 38 | 18 |
| guardian (live) | 615 | 302 | 115 to 40 | 19 |
| slate | 455 | 203 | 74 to 39 | 51 |
| theverge | 521 | 434 | 59 to 41 | 25 |
| cnn | 429 | 430 | 39 | 0 |

- **17 of 20 pages hold 350 MB or less**, or 13 counting the GPU's memory, which
  blocking hardly changes. The other three are The Verge, CNN and Google Docs.
- **The three that passed the limit don't any more.** After 60 seconds Independent
  held 267 MB, The Guardian 305 and The Verge 445: they had stopped growing.
- The requests blocked are few because each one would have brought more.
- **CNN saves nothing.** Its recording waits at a consent dialog, before any adverts:
  what it holds is its own.
- The other 14 pages had at most one request blocked, and hold what they did before.
- One block broke a page: The Verge shows no articles without `cdn.concert.io`, so
  that isn't on the list. Pages nobody has tried may have others.

Web Lite wasn't measured again. It runs no scripts, so all it saves is the adverts'
pictures and style sheets.

## The GPU's memory, counted and given back

What pages hold on the GPU now has a budget and a limit of its own in browser-host
(`src/budget.rs`), apart from the 350 MB target for a page's resident memory: no
new page opens over 300 MB, and browser-host starts afresh over 450 MB.
`BROWSER_HOST_GPU_MB` and `BROWSER_HOST_GPU_LIMIT_MB` change them.

Closed pages also give theirs back. The driver keeps freed buffers for using again,
and looks for old ones only as it frees another, which after the last page closes never
happens. So 5 seconds after a page closes, browser-host makes a small GPU context
and lets it go. In MB, with the page closed and resident memory trimmed:

| Page | On the GPU, before | After | Available in the system, before | After |
| --- | --: | --: | --: | --: |
| wikipedia | 114 | 0 | 844 | 957 |
| theverge | 159 | 0 | 688 | 849 |
| google-docs | 178 | 0 | 682 | 868 |

## Going from page to page

The bench opens each site in a view of its own. In the Web app one view goes from
site to site, and Servo keeps the pages it left in memory, up to 20
(`session_history_max_length`), so that Back is instant. browser-host now keeps one.
Resident and swapped out, in MB, in the Web app, live, with adverts blocked:

| After opening | 20 kept | 1 kept, first run | 1 kept, second run |
| --- | --: | --: | --: |
| arstechnica | 206 | 240 | 249 |
| and theguardian | 385 | 389 | 384 |
| and theverge | 705 | 584 | 620 |

The Verge on its own took 407. Back once shows the page before at once; Back again
loads the one before that afresh, which had its text within 2 seconds here.

## Hidden pages, dropped while memory is short

While there's no room for a new page (over a budget, or under 300 MB available in the
system), browser-host drops pages that have been hidden for 10 seconds, the one hidden
longest first (`src/dropped.rs`). It keeps the address, where Back and Forward go, how
far down the page was and what was typed in it, and loads the page again when its
window is shown. A new page that finds no room waits up to 8 seconds for hidden ones
to go. A page stays if it's playing sound, if it asks before it's left, or if it holds
a typed password, a chosen file or an editor of its own. What a page only had in its
scripts' memory is lost, as when it's reloaded.

The Guardian in the Web app, live, with the budget set to 250 MB:

| | Held (MB) | GPU (MB) | Available in the system (MB) |
| --- | --: | --: | --: |
| Shown | 339 | 98 | 638 |
| Window minimized, and a small page opened, which waited 3 s | 147 | 6 | 892 |
| Shown again | 300 | 84 | 670 |

## Several heavy pages, at the normal limits

On the Pi, live, in the Web app, one site after another in one window. Going to another
page isn't refused, however much is held:

| | Held (MB) |
| --- | --: |
| arstechnica | 250 |
| then theguardian | 378 |
| then theverge | 616 |
| then cnn | 787: over the limit of 750, so browser-host exited and the window closed |
| cnn alone | 452 |
| theverge, then cnn, with the page before kept for Back | 624 |
| theverge, then cnn, with none kept | 479 |

So the page before is kept only while less than half of each budget is in use
(`Budget::room_for_past`); otherwise Back loads it again. Servo goes by the setting as
the next page takes over, so a page kept while there was room stays until then. The
same steps again on the Pi:

| | Peak, then held (MB) |
| --- | --: |
| arstechnica | 208, 208 |
| then theguardian | 373, 373 |
| then theverge | 373, 348 |
| then cnn | 542, 542 |
| theverge, then cnn, then Back, which loads theverge again | 735 |

Back came that close to the limit because what a page left behind wasn't given back to
the system when another took over, only when a page closed or was hidden. Now it is, 2
seconds after the new page takes over and again once it has loaded, which took up to 26
ms. Recorded sites in one view in the build VM, whose software GL adds to every number:

| | Before both changes: peak, then held (MB) | Now (MB) |
| --- | --: | --: |
| arstechnica | 258, 258 | 252, 246 |
| then theverge | 710, 705 | 645, 613 |
| then cnn | 1,016, 1,016 | 772, 676 |
| then Back | 1,020, 1,020 | 881, 719 |
| then independent | 1,030, 1,030 | 728, 587 |

On the Pi, theverge, then cnn, then Back peaked at 589 MB, where it reached 735 before.

In four windows on the Pi (extra copies of Web: it has one window of its own), three
pages fitted, at 557 MB, and the fourth window said there wasn't enough memory. With two
windows minimized their pages were dropped and the fourth loaded, at 468 MB. Showing
both again loaded them with no look at the budget: 754 MB, and every window closed. Now
a dropped page loads again only if there's room. If there isn't within 8 seconds, or at
once if nothing could make any, the window says so, with Try Again. On the Pi, all four
windows stayed, at 655 MB, two of them saying so; with two closed, Try Again loaded one.

## One page that keeps growing

Over the limit, browser-host used to exit, and every page went with it. Now it stops one
page, and exits only if that doesn't help (`crates/browser-host/src/stop.rs`). Servo's
memory report says what each page holds, though not all of it. In the build VM, with two
small pages open and one grown to about 660 MB:

| What it grew by | Report took (s) | It shows of the page (MB) | Held once stopped (MB) |
| --- | --: | --: | --: |
| script objects | 0.2 | 603 | 92 |
| large buffers | 0.1 | 49, however many it holds | 91 |
| elements | 0.5 | 288 | 126, after 3 s |
| pictures and canvases | 0.1 | 169 | 113 |
| a script that never ends | no answer | | |

So the page stopped is the one that grew most since a report made when pages went over the
budget, if it accounts for a third of the growth; otherwise the last that loaded. If memory
isn't coming back after that, the next one is stopped.

On the Pi, with arstechnica and slate open, a page leaking 40 MB of buffers a second was
stopped at 757 MB, and 430 MB was held afterwards, with both sites still open. A first
version went by the report alone, and stopped slate.

An old page that leaks large buffers can still take others with it, as they loaded later.
A script that never ends can't be stopped, so browser-host still exits then, as it does if
memory grows a fifth past the limit, or the system has under 120 MB left, before a page can
be stopped. What pages hold on the GPU isn't told apart, so over that limit it exits too.

## Pictures, decoded at the size they're shown

An `html` node (Web Lite's pages, Mail's and Feeds') used to have each
picture decoded whole. Now its page is laid out at the sizes in the pictures' headers,
and a JPEG is decoded at a half, a quarter or an eighth of its size if that still covers
the pixels it's drawn at, as image nodes already did. PNGs still decode whole. The
recorded pages' pictures (the first 24, all Web Lite fetches), in a page 1,000 px wide on
the build machine:

| Page | Whole (MB) | As shown (MB) |
| --- | --: | --: |
| theverge | 332 | 7.5 |
| independent | 25.6 | 16.6 |
| cnn | 16.2 | 8.7 |
| slate | 3.8 | 3.8 |

The Verge names 1,920 px pictures that the recording lacks, so those were stand-ins of
that size. The GPU has a copy of each picture too, not counted here. Not measured on
the Pi yet.

In Servo (`browser-host --bench --pictures`, which lists a page's pictures), with adverts
blocked and the page scrolled through, in the build VM:

| Page | Resident (MB) | Pictures, whole (MB) | At the size they're shown (MB) |
| --- | --: | --: | --: |
| theverge | 710 | 59 | 1 |
| cnn | 719 | 75 | 18 |
| independent | 466 | 81 | 26 |
| arstechnica | 376 | 30 | 13 |
| slate | 389 | 8 | under 1 |
| duckduckgo | 441 | 8 | 1 |
| wikipedia | 427 | 6 | 5 |

Servo decodes every picture whole, before layout, and has no preference to change that.
Most of The Verge's 59 MB is pictures it never shows.

## What this means for the next phases

In the order the numbers suggest:

1. **Block adverts and trackers.** Done: see above.
2. **Count the GPU's memory** in the budget and the exit, and find out why it's still
   held after a page closes. Done: see above.
3. **Discard hidden pages** when memory is short. A second page cost 120 to 150 MB
   resident and 105 to 160 MB on the GPU. Done: see above.
4. **Cap decoded images**, in the compositor for Web Lite: done, see above. In Servo it
   would take changes to Servo itself, for 60 MB of a page's 700 at most.
5. Settings for the JavaScript heap (`js_mem_max` and the rest) need care: whether a cap is for
   each script thread or for them all decides if it helps on these pages.

The plan's `threadpools_*_workers_max` preferences are called `thread_pool_*_workers_max`
(and `thread_pool_workers_max`) in Servo 0.9.0; its other names are right.

## How to run it again

```
tools/pi-claim 192.168.86.51 "browser memory" --minutes 60
tools/pi-servo-bench 192.168.86.51 --pages tools/web-memory-pages.txt \
    --replay ~/pages -- --settle 15 --report --smaps
tools/pi-weblite 192.168.86.51 URL
tools/pi-release 192.168.86.51
```

`--record ~/pages` first makes the recordings that `--replay` plays back
(`tools/page-replay.ts`). They are other people's pages, so they aren't in the
repository. Things to know when comparing:

- The Guardian refuses the recording proxy, so it was measured live, both times.
- A recording can't answer every request: The Verge missed 10 of about 1,430, and
  OpenStreetMap 54 map tiles of 232. Those get a 404.
- The recordings were made on the build VM on 2026-12-30, the same day as the runs.
- `--report` makes a page grow while it is asked for, so the second run was without it.
- The bench blocks adverts and trackers, as the web service does; `--adverts` loads them.
- The bench stops a page at 750 MB, as the web service does, and is first in line if
  the kernel must stop something.

## Results over time

One row for each configuration measured. "Within" is pages of the 20 settled at
350 MB or less, and "exits" is pages that pass 750 MB within a minute (of the 11 run
that long).

| Date | Configuration | Within | Within, with the GPU | Exits |
| --- | --- | --: | --: | --: |
| 2026-12-30 | Servo 0.9.0's defaults (main at b6bd4025) | 13 | 9 | 3 |
| 2026-12-30 | Adverts and trackers blocked | 17 | 13 | 0 of the 3 that did |
