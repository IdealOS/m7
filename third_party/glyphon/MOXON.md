# glyphon 0.12.0, patched for Moxon

This is [glyphon](https://github.com/grovesNL/glyphon) 0.12.0 from crates.io
(MIT OR Apache-2.0 OR Zlib; see the LICENSE files), with its examples, benches
and dev-dependencies left out. The workspace uses it in place of the published
crate (`glyphon = { path = "third_party/glyphon" }` in the root Cargo.toml). It is
excluded from the workspace, so CI's fmt and clippy runs leave its code as
upstream wrote it. It's not under `vendor/`, which the image build fills with
`cargo vendor` (see image/package/idealos-userspace).

## What changed

Upstream uploads every glyph new to the atlas with its own `write_texture`. On
the Pi 4 (v3dv) each upload costs about 300 µs, while rasterizing the glyph
costs about 57 µs (`glyph-bench`, run with `tools/pi-bench`). A frame that shows
text at a size not drawn before, such as an email shown smaller to fit while its
window is resized, spent 60–115 ms preparing glyphs.

- `InnerAtlas` keeps its pixels on the CPU too (`pixels`, 4 MB for a 2048
  square mask atlas). A new glyph is copied there (`put`), and the end of
  `TextRenderer::prepare` uploads the rectangle that changed in one write
  (`TextAtlas::upload`).
- Growing the atlas copies the old pixels into the bigger ones and uploads
  them, rather than rasterizing every glyph again. Glyphs keep their places
  when the packer grows.
- `State` lost its now unused `queue`.

- Paints (for gradient text): `Cache::with_paint` adds WGSL that defines
  `painted(color, n, frame)` and reads a storage buffer at group 2 (the
  compositor's `paint.wgsl`); `TextArea::paint` picks one for its glyphs (0 for
  none), carried in a new `GlyphToRender::paint` attribute (location 6); the
  vertex shader passes the glyph's viewport position on for it; and
  `Viewport::set_paint` holds the bind group that `TextRenderer::render`
  binds. `Cache::new` keeps upstream's behaviour, with a `painted` that
  returns the colour.

- `Viewport::set_weight`: draws dark text heavier, by filling out its half-covered
  edges in the fragment shader (`filled`), the more the darker its
  colour. 0, the default, changes no pixel. It uses a spare word of `Params`.

- `TextAtlas::texture_bytes`: what the atlases take on the GPU, for the
  compositor's own count of its memory.

Marked in the source with `moxon:` comments. To move to a newer glyphon, copy its
crate here and apply the same changes, or drop this copy if upstream batches
its uploads.

## Upstream

To do: send the batched upload upstream as a PR to grovesNL/glyphon. As of
2026-12-09 there's no issue for it there. Related history:

- grovesNL/glyphon#33 (merged March 2023) removed an earlier CPU-side copy of the
  atlas (`texture_pending`) to save memory, and chose a `write_texture` per new
  glyph on the reasoning that uploads would be rare. They aren't rare when text
  is shown at many sizes (zoom, resize), and on v3dv each write is expensive.
  An upstream PR should keep that memory concern in mind: for example, pack a
  prepare's new glyphs into one staging buffer and record one
  `copy_buffer_to_texture` per glyph in one encoder, rather than keep the whole
  atlas on the CPU. Include glyph-bench's Pi numbers.
- grovesNL/glyphon#186 (merged 2026-12-01) copies the atlas on the GPU when it
  grows, instead of rasterizing every glyph again: our grow change upstream. A
  release with it makes ours unnecessary.
- grovesNL/glyphon#7 (open) asks for a configurable initial atlas size, which
  would replace `Renderer::grow_atlas`'s big-glyph trick.
