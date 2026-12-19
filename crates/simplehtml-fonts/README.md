# simplehtml-fonts

Fonts for [simplehtml](https://crates.io/crates/simplehtml). Their glyphs are
as wide as those of the faces email names most, so lines break and columns
fit as the sender saw them.

| CSS names | Drawn with |
|---|---|
| Arial, Helvetica | Liberation Sans |
| Times, Times New Roman | Liberation Serif |
| Courier, Courier New | Liberation Mono |
| Calibri | Carlito |
| Cambria | Caladea |
| Georgia | Gelasio |

Each family comes in regular, bold, italic and bold italic, about 7.5 MB in
all.

- `FACES` holds the font files' bytes.
- `families` says which family names to try for each of simplehtml's
  `Family` values.
- `GENERIC` says which of these fonts stand in for `sans-serif`, `serif` and
  `monospace` when the font system has nothing else.

## Licence

The fonts are under the SIL Open Font License 1.1, as their makers ship them.
Their licences are in `fonts/`. This crate's code is MIT or Apache-2.0, at
your option.
