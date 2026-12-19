# Painting a layout

`simplehtml::layout::layout` returns a `Layout`. Its `paints` field is a list of
draw commands, `Paint`s. simplehtml never draws anything itself: it is your
painter's job, whether that's a GPU compositor, a CPU rasterizer, a PDF writer
or a terminal. This page says what each command means, so you can write a
painter from it alone.

## The canvas

- **Units:** CSS pixels. To draw at a device scale (2× on a Retina screen,
  say), multiply every coordinate and size by it.
- **Origin:** the top-left of the document. `y` grows downwards.
- **Size:** `Layout::width` wide and `Layout::height` tall. When you scroll,
  subtract the scroll offset from every `y`.
- **Background:** first fill the whole view, not only the document, with
  `Layout::background`, the page's root background. When the page sets none
  it is transparent, so fill the view with your own default first.
- **Colours:** `Rgba`, 8 bits per channel, **not premultiplied**, in sRGB.
  Blend them over what's already drawn with ordinary source-over.
- **Order:** draw the paints in list order. Later ones are on top. Nothing is
  sorted by z-index, because layout already emits them in painting order.

## The commands

### `Fill { rect, color, radius }`
Fill `rect` with `color`. When `radius` is above 0, round all four corners
by that many pixels. It is used for backgrounds, list bullets and table cells.

### `Line { rect, color, dash }`
A dotted or dashed text decoration, such as an underline. Fill dashes `dash`
pixels long along `rect`, starting from its left edge, with gaps of the same
length between them. Solid decorations come as a `Fill`, not a `Line`.

### `Border { rect, widths, colors, styles, radius }`
A box's border, drawn inside `rect`, which is the box's border box. `widths`,
`colors` and `styles` hold one entry per side, in the order **top, right,
bottom, left**, as in CSS.
- A side is shown only when its width is above 0, its style isn't `None`, and
  its colour isn't fully transparent.
- When all four sides are shown with the same width and colour, draw one
  outline, `radius` rounded.
- Otherwise draw each side as a bar along its edge: the top one `widths[0]`
  tall across the full width, the right one `widths[1]` wide down the full
  height, and so on. `radius` is ignored for uneven borders.
- `Dashed` and `Dotted` may be drawn solid; the IdealOS compositor does.

### `Text { x, y, w, text, font, color, letter_spacing, node }`
One run of text: one line's worth, in one font and colour.
- `y` is the **baseline**. The glyphs' tops are at `y` minus the font's
  ascent.
- `x` is where the run starts.
- `w` is the run's width as layout measured it, through your `Measure`.
  Don't re-measure the run to place it, and don't wrap it: layout already
  broke the lines.
- `font` has the family, size, weight and italic flag. `Family` names a
  generic family (`Sans`, `Serif`, `Mono`) or one of the common email faces
  (Arial, Georgia and others). Draw each with a font whose glyph widths match
  the ones your `Measure` reported.
- `letter_spacing` is extra space after each character, already included in
  `w`.
- `node` is the text node it came from, for find-in-page and selection.

### `Image { rect, node, opacity }`
An image node's picture, stretched to `rect`. `node` points at the `Image` in
`doc.nodes[node]`; its `src` says where the picture comes from:
- `Cid`: an email attachment;
- `Data`: a `data:` URL;
- `Remote`: fetch it only if the user allows;
- `Relative`: next to the page;
- `None`: no source.

When you have no picture, draw a placeholder; the IdealOS compositor draws a
light grey box with a 1-pixel edge. `opacity` runs from 0 to 1. The image's
natural size, which you passed to `layout` as `image_size`, decides how much
room the image was given.

### `Background { clip, rect, repeat, node, opacity }`
A box's background picture, whose source is `node`, as for `Image`.
- Draw its first copy at `rect`.
- If `repeat[0]` is set, repeat it across; if `repeat[1]` is set, repeat it
  down. Copies go in both directions from the first one.
- Cut everything to `clip`, the area the box's background covers.

### `Clip { rect }` … `EndClip`
Everything between a `Clip` and its matching `EndClip` is cut to `rect`.
Clips nest: inside two of them, draw only where both rects allow. A clip is a
box's padding box, from `overflow: hidden` or a fixed height that cuts its
content off.

## What else a layout gives you

- **`links`:** each link's rectangles, in document order, which is also the
  Tab order. Use them to find which link was clicked, to draw focus rings,
  and for the accessibility tree.
  - `link` indexes `doc.links`.
  - `layout::TOGGLE` marks a `<details>` summary.
  - `layout::COMMAND` marks a first-party button with a command.
- **`anchors`:** where each `#fragment` target starts, so you can scroll to
  it.
- **`boxes`:** each node's border box, for hit-testing and selection.
- **`truncated`:** layout ran out of its work budget, so draw a note saying
  the rest was left out.
