//! The message, drawn into memory: the system's font and colours, without its compositor.

use ab_glyph::{Font, FontRef, ScaleFont, VariableFont, point};

const FONT: &[u8] = include_bytes!("../../osfonts/fonts/SpaceGrotesk.ttf");
const MONO: &[u8] = include_bytes!("../../osfonts/fonts/SpaceMono-Regular.ttf");

const BACKGROUND: u32 = 0x17_18_1b;
const TEXT: u32 = 0xf2_f2_f2;
const FAINT: u32 = 0x9c_9f_a6;
const BUTTON: u32 = 0xff_a7_33;
const BUTTON_OVER: u32 = 0xff_bd_66;
const ON_BUTTON: u32 = 0x1d_14_05;

/// How the text is laid out, in points: a point is a pixel on a screen 768 high.
const WIDTH: f32 = 640.0;
const MARGIN: f32 = 32.0;

/// The fonts, read once.
pub struct Fonts {
    normal: FontRef<'static>,
    bold: FontRef<'static>,
    mono: FontRef<'static>,
}

impl Fonts {
    pub fn load() -> Result<Fonts, String> {
        let font = |bytes| FontRef::try_from_slice(bytes).map_err(|e| format!("a built-in font: {e}"));
        let (mut normal, mut bold, mono) = (font(FONT)?, font(FONT)?, font(MONO)?);
        normal.set_variation(b"wght", 450.0);
        bold.set_variation(b"wght", 700.0);
        Ok(Fonts { normal, bold, mono })
    }
}

/// What the restart needs the user to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Moxon starts again.
    Moxon,
    /// The firmware couldn't be told to start Moxon, so it may start what's first in its
    /// own order.
    MaybeAnother,
}

/// What the message says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Whether it's a USB drive, as opposed to one inside.
    pub usb: bool,
    pub next: Next,
    /// The button was pressed.
    pub restarting: bool,
    /// What may tell a bad drive from a bad port (see `facts`).
    pub facts: Vec<String>,
    /// What the kernel said.
    pub lines: Vec<String>,
}

impl Message {
    fn drive(&self) -> &'static str {
        if self.usb { "USB drive" } else { "drive" }
    }

    fn title(&self) -> String {
        format!("Moxon lost its {}", self.drive())
    }

    fn paragraphs(&self) -> Vec<String> {
        let drive = self.drive();
        let mut all = vec![format!(
            "The {drive} Moxon runs from didn't come back when the computer woke up. What was saved \
             before it went to sleep should still be there, but Moxon has to restart."
        )];
        if self.usb {
            all.push("Check that the drive is plugged in, then restart.".into());
        }
        if self.next == Next::MaybeAnother {
            all.push(format!(
                "Windows, or another system on this computer, may start instead. If it does, restart \
                 again and choose the {drive} in the computer's boot menu."
            ));
        }
        all
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn has(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A picture of the screen, a pixel to a number: 0xRRGGBB.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

impl Picture {
    fn blend(&mut self, x: i32, y: i32, colour: u32, part: f32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let at = &mut self.pixels[y as usize * self.width + x as usize];
        let mix = |shift: u32| {
            let (from, to) = ((*at >> shift & 255) as f32, (colour >> shift & 255) as f32);
            ((from + (to - from) * part.clamp(0.0, 1.0)).round() as u32) << shift
        };
        *at = mix(16) | mix(8) | mix(0);
    }

    /// A rectangle with round corners.
    fn fill(&mut self, r: Rect, radius: f32, colour: u32) {
        for y in r.y as i32..=(r.y + r.h) as i32 {
            for x in r.x as i32..=(r.x + r.w) as i32 {
                // How far the pixel's middle is outside the rectangle the corners' centres make.
                let out = |p: f32, start: f32, size: f32| {
                    (start + radius - p).max(p - (start + size - radius)).max(0.0)
                };
                let (dx, dy) = (out(x as f32 + 0.5, r.x, r.w), out(y as f32 + 0.5, r.y, r.h));
                self.blend(x, y, colour, radius + 0.5 - dx.hypot(dy));
            }
        }
    }

    /// One line of text, its left end at `x` and its baseline at `y`.
    fn text(&mut self, font: &FontRef, size: f32, (x, y): (f32, f32), text: &str, colour: u32) {
        let scaled = font.as_scaled(size);
        let (mut x, mut last) = (x, None);
        for c in text.chars() {
            let id = font.glyph_id(c);
            x += last.map_or(0.0, |l| scaled.kern(l, id));
            if let Some(drawn) = font.outline_glyph(id.with_scale_and_position(size, point(x, y))) {
                let at = drawn.px_bounds().min;
                drawn.draw(|gx, gy, part| {
                    self.blend(at.x as i32 + gx as i32, at.y as i32 + gy as i32, colour, part);
                });
            }
            x += scaled.h_advance(id);
            last = Some(id);
        }
    }

    /// The pointer, with its tip at (`x`, `y`): a white arrow with a dark edge.
    fn arrow(&mut self, (x, y): (f32, f32), scale: f32) {
        let (tall, edge) = ((21.0 * scale) as i32, (scale * 1.3).ceil() as i32);
        // Down to its widest it's a right angle's half; below, it comes back in.
        let widest = tall * 7 / 10;
        for row in 0..tall {
            let wide = if row <= widest { row } else { (tall - row) * widest / (tall - widest) };
            let wide = wide * 9 / 10;
            for column in 0..=wide {
                let inside = column >= edge && column <= wide - edge && row < tall - edge;
                self.blend(x as i32 + column, y as i32 + row, if inside { 0xff_ff_ff } else { 0 }, 1.0);
            }
        }
    }
}

fn width(font: &FontRef, size: f32, text: &str) -> f32 {
    let scaled = font.as_scaled(size);
    let ids: Vec<_> = text.chars().map(|c| font.glyph_id(c)).collect();
    let kerns: f32 = ids.windows(2).map(|w| scaled.kern(w[0], w[1])).sum();
    ids.iter().map(|&id| scaled.h_advance(id)).sum::<f32>() + kerns
}

/// `text` in lines no wider than `limit`. A word wider than that is cut.
fn wrap(font: &FontRef, size: f32, text: &str, limit: f32) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let line = lines.last_mut().expect("never empty");
        let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if width(font, size, &longer) <= limit {
            *line = longer;
            continue;
        }
        let mut word = word.to_owned();
        while word.len() > 1 && width(font, size, &word) > limit {
            word.pop();
        }
        if line.is_empty() { *line = word } else { lines.push(word) }
    }
    lines
}

/// Draw `message` on a screen of `size` pixels, with the pointer at `pointer` if it has
/// one. Returns the picture, and where the button is.
pub fn draw(
    fonts: &Fonts,
    message: &Message,
    size: (usize, usize),
    pointer: Option<(f32, f32)>,
) -> (Picture, Rect) {
    let (w, h) = (size.0 as f32, size.1 as f32);
    // Big enough to read on any screen, and small enough for a narrow one.
    let scale = (h / 768.0).min(w / (WIDTH + 2.0 * MARGIN)).max(0.5);
    let pt = |v: f32| v * scale;
    let mut picture = Picture { width: size.0, height: size.1, pixels: vec![BACKGROUND; size.0 * size.1] };
    let left = (w - pt(WIDTH)) / 2.0;

    // What goes where: each line's font, size, colour and the room it takes.
    let mut rows: Vec<(&FontRef, f32, u32, f32, String)> = Vec::new();
    let mut gap = Vec::new();
    for line in wrap(&fonts.bold, pt(30.0), &message.title(), pt(WIDTH)) {
        rows.push((&fonts.bold, pt(30.0), TEXT, pt(38.0), line));
    }
    for text in message.paragraphs() {
        gap.push(rows.len());
        for line in wrap(&fonts.normal, pt(17.0), &text, pt(WIDTH)) {
            rows.push((&fonts.normal, pt(17.0), TEXT, pt(25.0), line));
        }
    }
    let button_after = rows.len();
    for text in &message.facts {
        for line in wrap(&fonts.normal, pt(14.0), text, pt(WIDTH)) {
            rows.push((&fonts.normal, pt(14.0), TEXT, pt(20.0), line));
        }
    }
    if !message.facts.is_empty() {
        gap.push(rows.len());
    }
    if !message.lines.is_empty() {
        rows.push((&fonts.normal, pt(13.0), FAINT, pt(22.0), "What the system reported:".into()));
        for text in &message.lines {
            for line in wrap(&fonts.mono, pt(12.5), text, pt(WIDTH)) {
                rows.push((&fonts.mono, pt(12.5), FAINT, pt(18.0), line));
            }
        }
    }
    let between = pt(14.0);
    let button_room = pt(28.0 + 44.0 + 36.0);
    let tall = rows.iter().map(|r| r.3).sum::<f32>() + gap.len() as f32 * between + button_room;
    let mut y = ((h - tall) / 2.0).max(pt(12.0));

    let label = if message.restarting { "Restarting…" } else { "Restart" };
    let mut button = Rect { x: left, y: 0.0, w: pt(150.0), h: pt(44.0) };
    for i in 0..=rows.len() {
        if i == button_after {
            button.y = y + pt(28.0);
            y += button_room;
        }
        let Some((font, size, colour, room, line)) = rows.get(i) else { break };
        if gap.contains(&i) {
            y += between;
        }
        y += room;
        picture.text(font, *size, (left, y - room * 0.25), line, *colour);
    }
    let over = pointer.is_some_and(|p| button.has(p));
    picture.fill(button, pt(3.0), if over || message.restarting { BUTTON_OVER } else { BUTTON });
    let middle = button.x + (button.w - width(&fonts.bold, pt(17.0), label)) / 2.0;
    picture.text(&fonts.bold, pt(17.0), (middle, button.y + pt(28.0)), label, ON_BUTTON);
    if let Some(at) = pointer {
        picture.arrow(at, scale);
    }
    (picture, button)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Message {
        Message {
            usb: true,
            next: Next::MaybeAnother,
            restarting: false,
            facts: vec!["This time USB port 2-1 reported: controller error, disconnect. ".repeat(2); 4],
            lines: vec!["usb 2-1: USB disconnect, device number 2 ".repeat(3); 6],
        }
    }

    #[test]
    fn it_fits_screens_of_every_size_with_all_it_can_say() {
        let fonts = Fonts::load().unwrap();
        for size in
            [(1366, 768), (1360, 768), (1024, 600), (800, 480), (1920, 1080), (3440, 1440), (1080, 1920)]
        {
            let (picture, button) = draw(&fonts, &full(), size, None);
            let row = |y: usize| &picture.pixels[y * size.0..][..size.0];
            for y in [0, 1, size.1 - 2, size.1 - 1] {
                assert!(row(y).iter().all(|&p| p == BACKGROUND), "{size:?}: something is cut off at row {y}");
            }
            assert!(button.x >= 0.0 && button.x + button.w <= size.0 as f32, "{size:?}");
            let at = (button.y + 4.0) as usize * size.0 + (button.x + button.w / 2.0) as usize;
            assert_eq!(picture.pixels[at], BUTTON, "{size:?}");
        }
    }

    #[test]
    fn it_names_windows_only_if_that_may_start() {
        let says = |m: &Message, word: &str| m.paragraphs().iter().any(|p| p.contains(word));
        let mut m = full();
        assert!(says(&m, "Windows") && says(&m, "boot menu") && says(&m, "plugged in"));
        m.next = Next::Moxon;
        assert!(!says(&m, "Windows"));
        m.usb = false;
        assert!(!says(&m, "plugged in") && !says(&m, "USB") && !m.title().contains("USB"));
    }

    #[test]
    fn the_button_lights_up_under_the_pointer() {
        let fonts = Fonts::load().unwrap();
        let (_, button) = draw(&fonts, &full(), (1366, 768), None);
        let on = (button.x + 5.0, button.y + 5.0);
        assert!(button.has(on) && !button.has((button.x - 1.0, button.y)));
        let (picture, _) = draw(&fonts, &full(), (1366, 768), Some(on));
        let corner = (button.y + button.h - 5.0) as usize * 1366 + (button.x + button.w - 5.0) as usize;
        assert_eq!(picture.pixels[corner], BUTTON_OVER);
    }
}
