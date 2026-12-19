# simplehtml-pictures

Loads the pictures of [simplehtml](https://crates.io/crates/simplehtml) pages.
Its `Loader` implements simplehtml's `PictureLoader` trait.

It takes a picture's bytes from wherever its source points:

- **`data:` URLs:** always.
- **An email's attachments:** by Content-ID.
- **Local files:** only for first-party pages, and only from inside the folder
  you give it.
- **The web:** only with the `http` feature, and only as `Loader::remote`
  allows. By default nothing is fetched. A remote picture in an email tells
  the sender you opened it, so mail apps ask first.

It decodes PNG, JPEG, GIF (the first frame) and WebP with the `image` crate's
pure-Rust decoders. A picture is skipped if it is over 5 MB, longer than 8192
pixels on a side, or more than 48 million pixels. These limits can be changed
with `Limits`.

```rust
use simplehtml::pictures::load_all;
use simplehtml_pictures::{Loader, MOST_PICTURES};

let doc = simplehtml::normalize(&html);
let pictures = load_all(&doc, &Loader::default(), MOST_PICTURES);
```

## Licence

MIT or Apache-2.0, at your option.
