# simplehtml corpus

Pages that `cargo test -p simplehtml` normalizes and lays out on every run, split by the embedder that shows them:

| directory | what | from |
|---|---|---|
| `mail/` | HTML email: transactional, newsletters, receipts, notifications | open-source email templates (Sendwithus, Postmark, Mailgun, Cerberus and others) and a few made by hand |
| `feeds/` | feed items' article HTML | the Rust and Go blogs' feeds, and NASA's news feed |
| `help/` | help pages shipped with the OS | the apps' own `help/` pages, and one made by hand |
| `store/` | app store listings: a first-party layout around an untrusted description | apps' AppStream metadata (CC0) in a listing layout made for this corpus |

Each `NAME.html` has beside it:

- `NAME.dump`: its tree at each media-query band
- `NAME.layout`: its layout at 360, 600 and 900 px, with fixed-width stand-in fonts
- `NAME.a11y`: its accessibility tree at 600 px
- `NAME.stats`: the work layout does at those widths, and the allocations it makes (`tests/stats.rs`)

`UPDATE_DUMPS=1 cargo test -p simplehtml` rewrites all four. Read the diff before you commit it.

## Adding a page

Every page has a row in its directory's `SOURCES.tsv` giving its source and license, and a test fails if it doesn't. Add pages with `tools/html-corpus-import.ts`, which removes template syntax, runs the page through `tools/anonymize-email`, and writes the row:

    node tools/html-corpus-import.ts mail NAME FILE --source URL --license SPDX

The anonymizer keeps the structure, styles and word lengths, and replaces words, links, pictures, class names and addresses. Read its `--check` output and the page itself before committing. The repo's own help pages are copied as they are (`--keep`).

Only add pages whose license allows copying them here: open-source templates, public-domain or openly licensed feeds, the repo's own pages. Never add mail from anyone's mailbox. For timing your own mail without committing it, use `html-bench --dir DIR`; to look at it, use `html-compare DIR`.
