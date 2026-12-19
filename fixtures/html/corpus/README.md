# HTML corpus pages, as IdealOS uses them

A copy of the pages in simplehtml's corpus ([IdealOS/simplehtml](https://github.com/IdealOS/simplehtml), `simplehtml/tests/corpus/`), for what IdealOS checks and measures with them:

- `crates/compositor/tests/html_snapshots.rs`: the compositor's drawing of the pages `crates/compositor/tests/html-snapshots/pages.txt` lists, against checked-in PNGs
- `crates/compositor/tests/paint_compare.rs`: simplehtml's CPU painter against those PNGs
- `make html-bench`, `make html-compare` and `crates/compositor/bench` (scrolling)
- `apps/editor/test/markdown.test.ts`, which keeps `editor/sample.html` in step with the Editor's Markdown preview

| directory | what | from |
|---|---|---|
| `mail/` | HTML email: transactional, newsletters, receipts, notifications | open-source email templates (Sendwithus, Postmark, Mailgun, Cerberus and others) and a few made by hand |
| `feeds/` | feed items' article HTML | the Rust and Go blogs' feeds, and NASA's news feed |
| `help/` | help pages shipped with the OS | the apps' own `help/` pages, and one made by hand |
| `store/` | app store listings: a first-party layout around an untrusted description | apps' AppStream metadata (CC0) in a listing layout made for this corpus |
| `editor/` | the Editor's Markdown preview of `apps/editor/test/sample.md` | this repository |

Each directory's `SOURCES.tsv` gives each page's source and license. simplehtml's copy is the one its tests check (with each page's tree, layout and accessibility dumps); add pages there, with its `tools/html-corpus-import.ts`, and copy them here when IdealOS should check them too. Never add mail from anyone's mailbox. For timing your own mail without committing it, use `html-bench --dir DIR`; to look at it, use `html-compare DIR`.
