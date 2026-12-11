# Fuzzing's regressions

Each file here is an input that once broke layout, found by fuzzing
(`../../fuzz/`), and fixed since. `../regressions.rs` checks every one on each
`cargo test` with the checks the fuzz targets run (`layout::check_widths`).

- `NAME.html`: a page. Its first line says which target found it and the
  widths it broke at.
- `NAME.tree.json`: a tree as a misbehaving normalizer worker could send one
  (the `layout_doc` target), with the widths and its pictures' sizes.

To keep a new crash: `../../fuzz/regress.sh TARGET ARTIFACT NAME`, then fix it.
