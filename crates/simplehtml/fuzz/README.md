# Fuzzing simplehtml

Four [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html) targets.
Each ends in the same checks (`check` in `src/lib.rs`): the tree passes
`Doc::validate`, and laid out at each width it passes `Layout::check` (finite,
non-negative, within reach of the page) without running out of fuel or cutting
recursion off, and laying it out with intrinsic widths kept, as a window being
resized does, gives what a fresh layout gives.

| target | input |
|---|---|
| `normalize` | any bytes, as HTML |
| `css` | a style sheet, then (after a NUL) an inline style, on a page of email elements |
| `layout_doc` | a tree built straight from the bytes, as a misbehaving normalizer worker could send; trees `validate` refuses are skipped |
| `email` | HTML from a grammar of nested layout tables, inline styles, media queries and any `display` on anything (`src/email.rs`) |

## Running

Needs a nightly toolchain and cargo-fuzz:

    rustup toolchain install nightly
    cargo install cargo-fuzz

Then, from the repository root, `make fuzz TARGET=email FUZZ_TIME=300`. Or by
hand, from this directory:

    ./seed.sh     # corpus/normalize and corpus/css from tests/corpus
    cargo +nightly fuzz run normalize -- -max_total_time=300 -dict=html.dict -max_len=131072

`corpus/`, `artifacts/` and `target/` are git-ignored.

## A crash

libFuzzer writes the input to `artifacts/TARGET/crash-…` and prints the
panic. To see the input as HTML (`email`) or as a tree (`layout_doc`), run it
again with `FUZZ_SHOW=1`:

    cargo +nightly fuzz tmin email artifacts/email/crash-…   # make it smaller first
    FUZZ_SHOW=1 cargo +nightly fuzz run email artifacts/email/minimized-from-…

Fix it with a test beside the code's other tests (or file an issue), and say
in the test that fuzzing found it.
