# Fuzzing simplehtml

Five [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html) targets.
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
| `resize` | a page of the test and perf corpus, a run of widths as a window being resized goes through, and its pictures' sizes: guards every cache layout keeps between widths (the cache oracle) on real pages |

## Running

Needs a nightly toolchain and cargo-fuzz:

    rustup toolchain install nightly
    cargo install cargo-fuzz

Then, from the repository root, `make fuzz TARGET=email FUZZ_TIME=300`, or
from this directory `./run.sh email 300`. `run.sh` seeds the corpora from the
test corpus and the regressions (`seed.sh`) and passes the dictionary and each
target's longest input; CI and the nightly run use it too.

`corpus/`, `artifacts/` and `target/` are git-ignored.

## In CI

Every pull request runs each target for a minute (`ci.yml`, the `fuzz` job;
a crash's input is in its `fuzz-crashes` artifact). Each night runs each for
an hour (`nightly.yml`), keeping the corpus it grows in the Actions cache, and
files an issue labeled `fuzzing` for a crash (`report-crash.sh`), with the
input as a page or tree and its bytes.

## A crash

libFuzzer writes the input to `artifacts/TARGET/crash-…` and prints the
panic. To see the input as HTML (`email`) or as a tree (`layout_doc`), run it
again with `FUZZ_SHOW=1`:

    ./fuzz.sh tmin email artifacts/email/crash-…   # make it smaller first
    FUZZ_SHOW=1 ./fuzz.sh run email artifacts/email/minimized-from-…

Keep it as a regression test, then fix it:

    ./regress.sh email artifacts/email/minimized-from-… negative-body-margin

That writes `../tests/regressions/negative-body-margin.html` (or `NAME.tree.json`
from `layout_doc` and `resize`) with the widths it broke at; `tests/regressions.rs` runs
every file there through the same checks on each `cargo test`. A test beside
the code it fixes, saying fuzzing found it, helps too.
