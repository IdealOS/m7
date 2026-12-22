# HTML renderer roadmap: features, performance, and testing

Snapshot as of 2026-12-09. Work is tracked in the epic [#447](https://github.com/IdealOS/m7/issues/447) and its sub-issues; update this file when the plan changes.

## Summary

Grow `simplehtml` by putting a safety net in place first, then adding features in order of what its embedders need (email and feeds first, then the app store, help screens and other first-party apps), with every feature landing behind tests and a measured cost. The plan has four parts that run together:

- **Correctness**: keep the existing text dumps, and add layout checks against headless Chromium (box positions, not just pixels), a much larger real-world email corpus, and pixel snapshots of the compositor's drawing.
- **Robustness**: fuzz `normalize` and `layout` continuously, and turn "no crash, no hang, bounded work" into an invariant the code enforces, so a bug like the table loop fixed in PR 437 becomes a bounded bad layout instead of a stack overflow.
- **Performance**: make layout incremental and cache shaped text, with explicit per-frame budgets on the Pi 4 (resize under 16 ms for a typical email).
- **Regression detection**: count work (words measured, boxes built, allocations) in CI, where it is deterministic, and keep wall-clock timing for a nightly Pi run, so a slowdown shows up on the PR that caused it.

The core rule for every change: a feature PR adds a corpus case and a Chromium reference, and does not raise the work counters on the existing corpus without saying why.

## Where the renderer is today

`simplehtml` (now its own repository, [IdealOS/simplehtml](https://github.com/IdealOS/simplehtml)) is about 6,400 lines of Rust in two stages. `normalize` (run in maild's and feedd's sandboxed `html-worker`) parses with html5ever, keeps a whitelist of elements and CSS properties, resolves the cascade per media-query width band, and emits a bounded `Doc` (20,000 nodes, depth 64, 10,000 cells, and at most 4 width bands, the ranges of view width between an email's `@media` breakpoints, each with its own resolved styles). `layout` takes a `Doc`, a width and a `Measure` trait, and returns paints, link areas, anchors and boxes. The compositor (`crates/compositor/src/html.rs`) measures with glyphon and draws the paints as quads and text runs.

**Supported**: block flow with margin collapsing, inline text and line breaking, inline-block, images, lists, HTML tables with auto column widths, colspan and rowspan, borders and radius, backgrounds as colours, opacity, white-space modes, text-transform, letter-spacing, word-spacing, vertical-align, media-query bands, and an accessibility tree. In first-party pages only (help, the app store), flexbox: rows and columns, wrap, grow and shrink, `justify-content`, `align-items` and `align-self`, `gap`, and auto margins; untrusted content (mail, feeds) lays `display: flex` out as a block. **Not supported, by design today**: floats, positioning, grid, bidi text, background images; in flexbox, `order`, baseline alignment, `align-content` and wrapped columns.

**Tests today**:

| Suite | What it checks | Size |
| --- | --- | --- |
| `tests/corpus.rs` | Normalized tree, layout at 360/600/900 px, and a11y tree as text dumps | 209 pages in `tests/corpus/{mail,feeds,help,store}`: open-source email templates, feed items, help pages, store listings, 7 made by hand |
| `tests/layout.rs`, `normalize.rs`, `a11y.rs` | Targeted unit cases | about 750 lines |
| `tests/budgets.rs` | A 400-story newsletter normalizes and lays out in under 3 s each | 2 tests |
| compositor `html` tests | Drawing, links, focus, zoom to fit | about 250 lines |
| compositor `css_conformance` | Pixel compare with headless Chromium, 2-level tolerance | background and border boxes only |
| `html-bench`, `tools/pi-html-bench` | Median ms per step for the corpus | manual runs |

**Recent lessons**:

- Resizing Mail with an email open cost 63 ms a frame on the Pi 4. PRs 436, 439, 441 and 443 brought it to about 33 ms by stepping zoom in 1/32s, keeping intrinsic widths between widths, cutting allocation, and keeping shaping when only size changes. Layout still runs from scratch on every frame, and each new word still means a glyphon shape.
- A GitHub Actions notification used `<span style="display: table-cell">` inside a link. The anonymous-table code wrapped it in a cell containing itself and recursed until the compositor's stack overflowed (fixed in PR 437). Nothing in the test suite would have found it: the corpus had no real-world email of that shape, and there is no recursion or work bound in layout.
- Budgets are wall-clock with a 3 s ceiling on a fast runner, so they catch only order-of-magnitude regressions. A 2x slowdown would pass CI and only show up on the Pi.

## Embedders and content profiles

The renderer becomes the system's document engine, the way WebKit is on Apple platforms, so it needs a stable embedding API and two content profiles instead of one email subset.

| Embedder | Content | Trust | What it needs most |
| --- | --- | --- | --- |
| Mail | Email HTML | Untrusted | Fidelity with what the sender saw; no remote fetch without consent |
| Feeds | Article HTML from feeds | Untrusted | Long pages, pictures, good typography |
| App store | Store pages and listings | First-party layout, untrusted descriptions | Card grids, native Install buttons, fast scrolling |
| Help | Help pages shipped with the OS | First-party | Flex, `details`, links that open apps and settings |
| Editor | Markdown preview of the user's notes | First-party (generated from the user's Markdown) | Inline styles and links (`doc:` links open documents), blob images |
| Other apps | Release notes, about screens, rich text | Either | A small, stable API to embed a page |

**Two profiles, one engine.** The profile is an option to `normalize`, not a second renderer:

- **Untrusted** (email, feeds, store descriptions): today's pipeline. Normalized in the sandboxed worker, with the element and property whitelist and the current limits. A layout feature is allowed here only once the fuzzers cover it.
- **First-party** (store, help, system screens): the same pipeline and tree, with more allowed: grid, full flex, positioning inside a parent, host elements and declarative forms, and higher limits. Still no JavaScript.
- **Mixed pages**: a store page is a first-party template with an untrusted description inside it. The description is normalized with the untrusted profile and spliced in as a subtree, so the profile applies per subtree.

Layout is identical for both profiles, so every correctness test, fuzzer and benchmark covers the one engine.

**The embedding API.** Give `simplehtml` and the compositor's `html` node a versioned public surface: load a tree, lay out at a width, paint, hit-test, and callbacks for links, actions, pictures, host elements (the embedder gives a size and draws a native widget in that box), selection, find and the accessibility tree. TypeScript apps reach it through the SDK as the `html` node plus action events. Changes to this surface follow the same compatibility rules as the tree format.

**Tests and benchmarks per embedder.** Split the corpus into `tests/corpus/{mail,feeds,store,help}`, add benchmarks for scrolling a store grid and a long feed article, and fuzz both profiles.

## Feature roadmap

Pick features by what real messages lose, not by the CSS spec. The first step is a **dropped-feature census**: `normalize` already discards unsupported elements and properties, so have it count what it drops (property name, value class, element), run it over the real-world corpus (see Correctness testing), and rank by how many messages each one affects. Re-run the census each quarter; it is the backlog.

The phases below are the expected order based on how marketing and notification email is built today. The census can reorder them. No feature phase starts until milestones M1 to M3 are done (see Sequencing): first a solid baseline of tests, fuzzing and perf gates, then the performance work, then features. Invoker commands and the rest of Phase 4 come last.

| Phase | Features | Why it matters |
| --- | --- | --- |
| 1. Email fidelity | `align=left/right` and `float` on images and tables (simple float model: left/right only, clear, no float-around-float stacking edge cases at first); `overflow-wrap` and `word-break` for long URLs and tokens; `max-height` and `min-height` (with the existing `overflow: hidden`, this hides preheader text that should never show); `text-decoration-color` and style; `background-image` on cells and tables for hero banners and bulletproof buttons, using the existing picture fetch policy | These are the most common reasons a newsletter or receipt looks broken. Hidden preheaders showing up and long URLs overflowing are visible in nearly every inbox |
| 2. Text quality | Unicode line breaking (UAX 14) instead of space splitting; soft hyphens; bidi (UAX 9) for mixed RTL and LTR, building on the existing `rtl` corpus page; `text-overflow: ellipsis`; better `justify`; metric-compatible built-in fonts for the families email names most | Correct text matters in every embedder, including plain replies, feed articles and non-English content |
| 3. App layouts | Full flexbox (wrap, grow, shrink, align, gap); CSS grid with fixed, `fr` and `auto-fill` tracks; `position: relative` and `absolute` inside a positioned parent; `box-shadow`, gradients, `aspect-ratio`, `object-fit`; `:hover` and `:focus` styles | The app store, help and system screens are pages we write. They need card grids, toolbars and badges, and building those from tables would be a step backwards |
| 4. Embedding and interaction | Host elements the embedder draws as native widgets (an Install button, a rating, a video); Invoker commands (`commandfor`/`command`) with `dialog` and `popover`, custom `--commands` delivered to the host app; declarative forms whose submit goes to the host app as an action; text selection and copy; find in page; `details`/`summary`; lazy pictures and viewport-only layout for long pages | This turns the viewer into an engine other apps build on |

**App help and docs are the first first-party embedder**, so Phase 3 starts with what they need, pulling a few items forward from Phase 4: flex for callouts, toolbars and step lists; `details`/`summary` for collapsible sections; text selection and copy (code samples); find in page; and links that open apps and settings. Grid, positioning and host elements follow for the app store. The help corpus (`tests/corpus/help/`) and a help-page benchmark land before these features do. The Editor's Markdown preview moves onto the renderer in the same phase ([#504](https://github.com/IdealOS/m7/issues/504)): today it builds widgets and drops inline styles, and as an `html` node it gets emphasis, inline code and real links.

What stays out in every profile: JavaScript, `position: fixed`, animations, and fetching web fonts. Interaction is declarative instead, using the standard [Invoker Commands API](https://developer.mozilla.org/en-US/docs/Web/API/Invoker_Commands_API) (Baseline 2025): a `button` with `commandfor` and `command`. The renderer handles the built-in commands itself (`show-modal` and `close` on `dialog`, `show-popover`, `hide-popover` and `toggle-popover` on `popover` elements), alongside `details`. Custom `--name` commands, which on the web fire a `command` event for script, go to the embedding app as an action event with the command name and target id instead. A help page can then open a dialog, toggle a section, or send `--open-settings` to its app with no script, and the same markup still works in a browser.

**Built-in fonts instead of web fonts.** `font-family` used to fold into three families (drawn with Inter, DejaVu Serif and Space Mono), so line breaks and table widths differed from what the sender saw. Phase 2 ships open-licensed fonts whose glyph widths match the fonts email asks for, and maps names to them in `normalize` (done in #802: the first name in the list with a face wins, as in a browser, and Liberation 2.1.5 was picked over Arimo/Tinos/Cousine for being smaller):

| Email asks for | Draw with |
| --- | --- |
| Arial, Helvetica | Liberation Sans (or Arimo) |
| Times, Times New Roman | Liberation Serif (or Tinos) |
| Courier, Courier New | Liberation Mono (or Cousine) |
| Georgia | Gelasio |
| Calibri | Carlito |
| Cambria | Caladea |
| Verdana, Tahoma, Segoe, unknown names | Inter, as today |

The census decides whether other names (Verdana first) earn a slot. Costs to check before shipping: image size with regular, bold and italic of each, glyph atlas memory on the Pi, each font's license, and the tree format change as `Family` gains variants (see the compatibility rules below). Corpus dumps measured with `FixedMeasure` do not change; pixel snapshots do, and should move closer to Chromium.

**Tree format compatibility.** Mail stores the normalized tree (up to 512 KB per message) and the compositor refuses a `Doc` whose `version` differs. New style fields will change that format. Two rules keep stored mail readable:

- Additive fields get `#[serde(default)]` so old trees still load, and do not bump `VERSION`.
- A breaking change bumps `VERSION`, and maild re-normalizes from the stored HTML when it reads an older tree, rather than showing an error. Add a test that loads a checked-in version-1 tree after every change.

## Performance strategy

Set budgets on the Pi 4, make layout report the work it does, then attack the biggest counter. The budgets:

| Scenario (Pi 4, Mail reading pane) | Today | Target |
| --- | --- | --- |
| Resize frame, typical newsletter | about 33 ms | under 16 ms (60 fps) |
| First layout, typical email | measure in step 1 | under 50 ms |
| First layout, 400-story newsletter | measure in step 1 | under 300 ms |
| Scroll frame | no layout (already) | no layout, no shaping |
| Feeds: normalize per item in the worker | measure in step 1 | under 20 ms |

**Step 1: make the work visible.** Add a `LayoutStats` struct returned beside `Layout`: boxes built, text runs, words measured, cache hits and misses, table passes, lines broken, and paints emitted. `html-bench` prints it next to the timings. These counters are deterministic, so CI can gate on them (see Benchmarks and CI). Add `tracing` spans around normalize, cascade, intrinsic widths, table layout, line breaking and paint conversion so a Pi profile shows where the time goes without `perf` setup.

**Step 2: the expected wins, in order of payoff for resize.**

1. **Measure each word once per document, not once per layout.** Segment text into words when the `Doc` loads, intern them, and keep their widths in a flat array per font. Line breaking then becomes arithmetic over floats, and a resize frame does no hash lookups or string work. This builds on PR 443's size-independent shaping.
2. **Reuse subtree layouts whose width did not change.** Cache each block's laid-out fragment by node, available width and band. In a 600 px email table inside a resizing window, most cells keep their width, so most of the page is reused. Intrinsic widths (PR 439) are already kept this way; this extends it to final layout.
3. **Lay out only what is on screen during a live resize.** Lay out down to the viewport bottom plus one screen, estimate the rest from the previous height, and finish when the resize settles. Long emails get the biggest gain.
4. **Cheaper measurement in the compositor.** The `Cache::width` miss path builds a glyphon `Buffer` per word. Measure with the shaper directly (rustybuzz through cosmic-text's shape cache) and skip buffer and layout-run setup.
5. **Lighter paints.** `Paint::Text` owns a `String`. Point into the document's text instead, and give paints stable ids so the compositor can keep glyph runs and quads across frames when a paint did not move.
6. **Tables.** Count passes per table and keep them to two (measure, place). Cache column widths per table and width, like intrinsics.

**Rules for every perf change**: show the counter and Pi timing before and after in the PR, keep the corpus dumps byte-identical (a perf change must not change layout), and add the scenario to `html-bench` if it is new.

## Correctness testing

Test at five levels, each catching a different kind of bug, and make Chromium the reference for what "correct" means. All references are checked in, so `cargo test` needs no browser, the same way `css_conformance` works today.

| Level | What it checks | Reference | Catches |
| --- | --- | --- | --- |
| 1. Unit tests | One property or element at a time | Hand-written assertions | Parsing and cascade bugs |
| 2. Text dumps (existing) | Tree, layout and a11y as text at 360, 600, 900 px | Reviewed diffs, `UPDATE_DUMPS=1` | Any change at all, for review |
| 3. Chromium layout boxes | Every element's box and every line box | Headless Chrome with the Ahem font | Wrong layout, measured against a browser |
| 4. Pixel snapshots | The compositor's drawing of each corpus page | Checked-in PNGs from the lavapipe runner | Clipping, borders, baselines, zoom |
| 5. Invariants and oracles | Properties that must hold for any input | The renderer itself | Cache bugs, NaN, out-of-bounds boxes |

**Level 3, Chromium layout references.** Extend `tools/css-conformance.ts` with a layout mode. It loads each case in headless Chrome with the Ahem test font (every glyph a 1em square, the font web-platform-tests uses for this), tags each element, and records `getBoundingClientRect` for elements and `Range.getClientRects` for text lines. A new `AhemMeasure` in Rust gives the same metrics, so `layout` with it should match Chrome to within 1 px. Each case lists its known differences in an expectations file (`pass`, or `fail: floats not supported`). CI fails if a passing case starts failing, and the pass count can only go up. When a feature lands, its cases flip from `fail` to `pass` in the same PR, which is the feature's proof.

**Level 3b, a web-platform-tests subset.** Import the CSS 2.1 block, inline, margin-collapsing, list and table tests from WPT that use only supported properties, run them through the same box comparison, and track the pass rate per area. This is where edge cases come from that no email would show us until it breaks. Done in simplehtml's `simplehtml/tests/wpt/` (imported by its `tools/wpt-import.ts`, checked by `tests/wpt.rs`). Besides the pages that match, each area counts how many of Chrome's boxes and line boxes match in size and in place. Most pages differ somewhere, often only by a margin near the top, so these counts are what catch a change in line breaking. All of them can only go up.

**Level 4, pixel snapshots.** The CI screenshots job already renders on Mesa's software Vulkan. Add a test that draws each corpus page at 600 px through `compositor::headless::Offscreen` and compares with a checked-in PNG, with the per-channel tolerance and edge masking `css_conformance` uses. On a mismatch, upload the expected, actual and diff images as a CI artifact.

**Level 5, invariants and oracles.** Run these over every corpus page and every fuzz input:

- Every box and paint coordinate is finite, sizes are non-negative, and the height is under `MAX_LENGTH`.
- Layout is deterministic: the same `Doc` and width give byte-identical dumps.
- **Cache oracle**: laying out through a random sequence of widths with kept caches (`Intrinsics`, and later the fragment and word caches) gives the same result as a fresh layout at each width. Every performance step in this plan adds a cache, and this one test guards all of them.
- JSON round trip of the tree is exact (exists for 3 pages; extend to all).

**The real-world corpus.** Seven hand-made pages are not enough; PR 437's bug came from a real GitHub email. Grow to a few hundred messages in `tests/corpus/{mail,feeds,help,store}/` (started in M2 with 202 real pages; see the corpus README for sources and licenses):

- Open-source templates: MJML, Foundation for Emails, Cerberus, and the Mailchimp and Postmark template sets.
- Notifications from GitHub, Google, Apple, Amazon, banks, airlines and calendar invites, taken from a maintainer's own mailbox with permission.
- Feed items from the feeds Ideal OS ships with, and the help pages.

Add a `tools/html-anonymize` script that keeps structure, styles and text lengths but replaces words with same-length filler, rewrites URLs and addresses, and drops images to sized placeholders. Nothing goes into the corpus without passing through it. Each real message gets text dumps (level 2) and a pixel snapshot (level 4); only cases worth reviewing get Chromium box references.

**A comparison page for humans.** A `make html-compare` target writes one HTML page that shows each corpus case in Chrome beside the simplehtml rendering, with failing cases first. Reviewers use it to judge a dump diff quickly.

## Robustness: crashes and hangs

No email may crash or hang the compositor. Get there in two ways: bound the work in code so a bug degrades to a bad layout, and fuzz continuously so the bugs are found before an email finds them.

**Bounds in the code (do these first, they are small).**

- **Depth guard.** Pass a depth through `block_box`, anonymous table construction and inline layout, and stop descending past a fixed limit (for example 2 × `Limits::depth`). A stack overflow cannot be caught, so this is the only defence against the PR 437 class of bug.
- **Fuel.** Give each layout a work budget proportional to the tree (for example 200 units per node), spent per box, line and table pass. When it runs out, layout stops, returns what it has, and sets `Layout::truncated`. The compositor shows the partial page with a note, never a hang.
- **Contain panics.** Wrap the compositor's `lay_out` in `catch_unwind`. A panic marks that message as not displayable and falls back to its plain-text part, instead of taking down the desktop.
- **Report it.** Log fuel exhaustion, depth cut-offs and panics with the message id, so they show up in `tools/pi-report`.

**Fuzzing.** Add `simplehtml/fuzz` (now in IdealOS/simplehtml) with cargo-fuzz targets:

| Target | Input | Asserts |
| --- | --- | --- |
| `normalize` | Arbitrary bytes as HTML | No panic; output passes `Doc::validate` |
| `css` | Arbitrary style sheets and `style` attributes | No panic; rule and selector limits hold |
| `layout_doc` | A structured `Doc` built with `arbitrary` inside `Limits`, plus a width | No panic; fuel never runs out; invariants from level 5 hold |
| `email` | Grammar-generated HTML that mixes table, inline and block displays on any element, nested tables, huge spans and widths | Same as above, end to end |
| `resize` | A corpus page and a random sequence of widths | Cache oracle: incremental result equals fresh layout |

The `email` generator matters most. PR 437 was `display: table-cell` on a `span` inside a link, which a byte-level fuzzer is unlikely to build but a generator that assigns random `display` values to random elements finds quickly. Seed every target with the whole corpus and a dictionary of HTML and CSS tokens.

**Where fuzzing runs.**

- **Every PR**: each target for 60 seconds on the checked-in seed corpus. Short, but it catches the obvious.
- **Nightly**: each target for an hour, with the growing fuzz corpus kept between runs (in the Actions cache or a `fuzz-corpus` branch). A crash opens an issue with the minimized input attached.
- **Every finding becomes a test**: the minimized input goes into `tests/regressions/` with a one-line note of what it broke, and runs in `cargo test` forever.

**Real-world replay.** Add a `html-replay` tool that runs normalize and layout over a directory of `.eml` files (a local mailbox export, never committed) with fuel and timing on, and lists any message that panics, runs out of fuel, or takes over 200 ms. A maintainer can run it over their own mail on the Pi; each hit goes through `html-anonymize` into the corpus. It is `make html-replay ARGS=DIR` here and `tools/pi-html-replay HOST DIR` on the Pi (#472).

## Benchmarks and CI regression detection

Gate PRs on measurements that do not vary from run to run, and use wall-clock time only where the hardware is stable. GitHub runners vary by 10 to 20 percent between runs, and the one Pi is shared, so a timing gate on either would be flaky or blocking.

| Tier | Runs | Measures | Gate |
| --- | --- | --- | --- |
| 1. Work counters | Every PR, in `cargo test` | `LayoutStats` per corpus page, and allocation counts from a counting allocator | Fails on any increase until the snapshot is updated |
| 2. Instruction counts | Every PR, new CI job | CPU instructions per benchmark with `iai-callgrind` (Valgrind), compared to `main` | Fails above +3% on any benchmark |
| 3. CI wall clock | Every PR and `main` | `html-bench` medians on the runner | None; shown in the job summary |
| 4. Pi nightly | Nightly, with an exclusive Pi lease | `tools/pi-html-bench` medians, peak memory | Opens an issue when a median moves more than 10% from its 7-night median |

**Tier 1** works like the corpus dumps: a `NAME.stats` file next to each page, rewritten with `UPDATE_DUMPS=1`. A PR that makes layout do more work shows it as a diff, and the reviewer sees exactly which counter rose (words measured, boxes, table passes, allocations). This is the cheapest and most precise signal, and it would have flagged every cost the resize thread found.

**Tier 2** catches CPU regressions that counters miss, such as a slower hash or an extra copy. Instruction counts under Valgrind are repeatable to well under 1%, so a 3% threshold is safe. The job runs `main`'s benchmarks from the Actions cache as the baseline and writes a before and after table to the job summary.

**The benchmark set** (shared by tiers 2 to 4):

- Each corpus page: normalize, first layout, and a 60-frame resize from 600 px to 360 px with caches kept.
- The 400-story newsletter, cold and warm.
- The 20 heaviest real-world messages by layout time.
- Feeds: normalizing a batch of 50 feed items.
- Drawing a screenful (offscreen) and scrolling it, which should do no layout.

**Tier 4, the Pi.** Run a self-hosted GitHub Actions runner on a dev machine on the same network, not on the Pi itself. A scheduled job claims the Pi with `tools/pi-claim --wait 60`, runs `tools/pi-html-bench`, releases it, and commits the results to `docs/bench/html/` the way the screenshots job commits images. A small chart page over that history shows each benchmark's trend. Running on the dev machine keeps the Pi free during the day and respects the lease rules in AGENTS.md.

**Policy.** A PR that raises a counter or instruction count says why in its description, with Pi numbers if the change is large. A PR that lowers them updates the snapshots so the gain is locked in.

## Sequencing and how a feature lands

Build the safety net before adding features or caches, because both make layout harder to reason about. The four milestones below run in order; within each, the four workstreams can proceed in parallel PRs.

| | M1 Safety net | M2 Measure, fuzz | M3 Fast resize | M4 Features |
| --- | --- | --- | --- | --- |
| **Tests** | Ahem measure and Chromium box refs, stats snapshots | 100+ real emails, pixel snapshots | Cache oracle, WPT subset | Bidi and line-break WPT cases |
| **Robustness** | Depth guard, fuel, `catch_unwind` in the compositor | cargo-fuzz targets, nightly fuzz runs | Resize fuzz target, `html-replay` on Pi | Grammar fuzzer for flex and floats |
| **Performance** | `LayoutStats` and tracing spans | iai-callgrind gate, Pi nightly bench | Word arena, fragment cache, viewport layout | Lighter paints, two-pass tables |
| **Features** | Dropped-feature census on corpus | No new features; census ranks the backlog | No new features; perf work only | Email fidelity, then text quality |
| **Done when** | No input can crash or hang layout | A regression fails on its own PR | Resize under 16 ms on the Pi 4 | Census top 10 gaps closed |

M1 is small (a few PRs) and removes the crash and hang risk right away. M2 builds the baseline: the real-world corpus, Chromium references, fuzzing and CI perf gates. M3 spends that baseline on performance, with the cache oracle guarding every new cache. No new features land in M1 to M3 apart from bug fixes; the census only ranks the backlog. Feature phases start in M4, with Phase 1 (email fidelity) and Phase 2 (text quality) first, and the help-driven Phase 3 after.

Between M3 and the feature phases sits a research step on better use of async and threads ([#480](https://github.com/IdealOS/m7/issues/480)): prototype laying out off the main thread, measuring words in parallel on first load, normalizing feed items in parallel batches, and overlapping HTML and CSS parsing, measure each on the Pi 4 against the faster M3 code, and build only what pays off. Done: [html-threads.md](html-threads.md) has the numbers. Measuring a new page's words on threads pays and is being built; the other three were dropped.

**Checklist for a feature PR:**

1. Add a census line showing how many corpus messages use it.
2. Add small cases under `tests/corpus/features/<name>/` with Chromium box references, marked `fail` first.
3. Implement it in `normalize` (whitelist, cascade) and `layout`, with unit tests.
4. Flip the cases to `pass`, review the dump and pixel diffs on existing pages, and update them.
5. Show the stats and instruction-count diff. Any rise needs a reason.
6. Add a grammar rule for the feature to the `email` fuzzer and run it locally for 10 minutes.
7. Check tree-format compatibility (serde defaults, or a version bump with re-normalize).

**Checklist for a performance PR:** dumps and pixel snapshots unchanged, stats or instruction counts down, Pi before and after numbers in the description, and the cache oracle extended if the change adds a cache.

**Open questions**

- Can the real-world corpus include anonymized messages from a maintainer's mailbox, and is anonymized structure enough privacy for a public repo?
- Is a self-hosted runner on a dev machine acceptable for the nightly Pi benchmark, or should it stay a manual `tools/pi-html-bench` run?
