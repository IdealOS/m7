# PDF corpus

Real PDFs that `tests/corpus.rs` checks on every `cargo test` and that
`pdf-perf` (`make pdf-bench`) times by default. Only files whose licence lets
anyone copy them go here. Keep everything else, such as personal documents and
books under copyright, on your own disk and point the bench at it:
`make pdf-bench DIR="~/Documents/Books & Papers"`.

| File | Pages | What it exercises | Source and licence |
| --- | ---: | --- | --- |
| `naturalistic-programming.pdf` | 52 | A journal article made by iText: two-column front matter, monospaced code, tables, footnotes, 424 KB | O. Pulido-Prieto and U. Juárez-Martínez, "A Model for Naturalistic Programming with Implementation", *Applied Sciences* 9(18), 2019, [doi:10.3390/app9183936](https://doi.org/10.3390/app9183936). [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Unchanged. |
| `smalltalk-evolution-excerpt.pdf` | 8 | pdfTeX (ACM's acmart) restamped by iText: embedded subset fonts, photos and scanned drawings with soft masks, small icons repeated many times, a references page | D. Ingalls, "The Evolution of Smalltalk: From Smalltalk-72 through Squeak", *Proc. ACM Program. Lang.* 4 (HOPL), 2020, [doi:10.1145/3386335](https://doi.org/10.1145/3386335). [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Changed: pages 1, 5, 7, 10, 16, 20, 61 and 101 of 101 taken out with pypdf, to keep it at 3 MB. |

`golden/` holds pictures of a few pages, 400 px wide, as hayro drew them when they
were last checked by eye. `UPDATE_GOLDEN=1 cargo test -p pdf --test corpus` writes
them again.

## Adding a file

1. Check the licence: CC BY, CC BY-SA, CC0 or public domain (US government works).
   Non-commercial and no-derivatives licences don't go in this repository.
2. Keep it small. Take out pages with pypdf if needed, and say so above.
3. Add it to `FILES` in `tests/corpus.rs` with its page count and some words from
   page 1, and to the table above.
