//! Which parts of a text are emoji, and setting those in the emoji font.
//!
//! Font fallback alone gets emoji wrong. It looks further only for characters the
//! text's own font lacks, and Inter has a plain ❤, so "❤️" would stay black. On
//! the device DejaVu Sans, which has many emoji as outlines, would come first. And
//! a fallback must have the text's weight, so bold text would find no Noto Color
//! Emoji, which is regular only. So emoji are found first, as Unicode says they
//! look (UTS #51), and given the emoji font by name: ❤ is a character of the
//! text's font, "❤️" (with a variation selector) an emoji.

use std::ops::Range;

use cosmic_text::{Align, Attrs, AttrsList, AttrsOwned, Buffer, Family, Shaping, Style, Weight};
use unicode_segmentation::UnicodeSegmentation;

use crate::EMOJI_FAMILY;

/// Characters that are emoji with nothing after them, from Unicode 18's
/// `emoji-data.txt`. Under U+10000, those with Emoji_Presentation: the rest there
/// (❤ ☀ ▶ ©) are text unless a variation selector says otherwise. Past it, all
/// with Emoji: a few (🌡 🛠) are text by default, but our text fonts lack them.
const EMOJI: &[(u32, u32)] = &[
    (0x231a, 0x231b),
    (0x23e9, 0x23ec),
    (0x23f0, 0x23f0),
    (0x23f3, 0x23f3),
    (0x25fd, 0x25fe),
    (0x2614, 0x2615),
    (0x2648, 0x2653),
    (0x267f, 0x267f),
    (0x2693, 0x2693),
    (0x26a1, 0x26a1),
    (0x26aa, 0x26ab),
    (0x26bd, 0x26be),
    (0x26c4, 0x26c5),
    (0x26ce, 0x26ce),
    (0x26d4, 0x26d4),
    (0x26ea, 0x26ea),
    (0x26f2, 0x26f3),
    (0x26f5, 0x26f5),
    (0x26fa, 0x26fa),
    (0x26fd, 0x26fd),
    (0x2705, 0x2705),
    (0x270a, 0x270b),
    (0x2728, 0x2728),
    (0x274c, 0x274c),
    (0x274e, 0x274e),
    (0x2753, 0x2755),
    (0x2757, 0x2757),
    (0x2795, 0x2797),
    (0x27b0, 0x27b0),
    (0x27bf, 0x27bf),
    (0x2b1b, 0x2b1c),
    (0x2b50, 0x2b50),
    (0x2b55, 0x2b55),
    (0x1f004, 0x1f004),
    (0x1f0cf, 0x1f0cf),
    (0x1f170, 0x1f171),
    (0x1f17e, 0x1f17f),
    (0x1f18e, 0x1f18e),
    (0x1f191, 0x1f19a),
    (0x1f1e6, 0x1f1ff),
    (0x1f201, 0x1f202),
    (0x1f21a, 0x1f21a),
    (0x1f22f, 0x1f22f),
    (0x1f232, 0x1f23a),
    (0x1f250, 0x1f251),
    (0x1f300, 0x1f321),
    (0x1f324, 0x1f393),
    (0x1f396, 0x1f397),
    (0x1f399, 0x1f39b),
    (0x1f39e, 0x1f3f0),
    (0x1f3f3, 0x1f3f5),
    (0x1f3f7, 0x1f4fd),
    (0x1f4ff, 0x1f53d),
    (0x1f549, 0x1f54e),
    (0x1f550, 0x1f567),
    (0x1f56f, 0x1f570),
    (0x1f573, 0x1f57a),
    (0x1f587, 0x1f587),
    (0x1f58a, 0x1f58d),
    (0x1f590, 0x1f590),
    (0x1f595, 0x1f596),
    (0x1f5a4, 0x1f5a5),
    (0x1f5a8, 0x1f5a8),
    (0x1f5b1, 0x1f5b2),
    (0x1f5bc, 0x1f5bc),
    (0x1f5c2, 0x1f5c4),
    (0x1f5d1, 0x1f5d3),
    (0x1f5dc, 0x1f5de),
    (0x1f5e1, 0x1f5e1),
    (0x1f5e3, 0x1f5e3),
    (0x1f5e8, 0x1f5e8),
    (0x1f5ef, 0x1f5ef),
    (0x1f5f3, 0x1f5f3),
    (0x1f5fa, 0x1f64f),
    (0x1f680, 0x1f6c5),
    (0x1f6cb, 0x1f6d2),
    (0x1f6d5, 0x1f6d9),
    (0x1f6dc, 0x1f6e5),
    (0x1f6e9, 0x1f6e9),
    (0x1f6eb, 0x1f6ec),
    (0x1f6f0, 0x1f6f0),
    (0x1f6f3, 0x1f6fc),
    (0x1f7e0, 0x1f7eb),
    (0x1f7f0, 0x1f7f0),
    (0x1f90c, 0x1f93a),
    (0x1f93c, 0x1f945),
    (0x1f947, 0x1f9ff),
    (0x1fa70, 0x1fa7c),
    (0x1fa80, 0x1fac6),
    (0x1fac8, 0x1fac8),
    (0x1facc, 0x1fadd),
    (0x1fadf, 0x1faeb),
    (0x1faef, 0x1fafa),
];

/// Asks for the character before it as text, and as an emoji.
const TEXT_STYLE: char = '\u{fe0e}';
const EMOJI_STYLE: char = '\u{fe0f}';
/// Makes a digit, `#` or `*` a keycap.
const KEYCAP: char = '\u{20e3}';

fn is_emoji(c: char) -> bool {
    let c = c as u32;
    let after = EMOJI.partition_point(|&(first, _)| first <= c);
    after > 0 && c <= EMOJI[after - 1].1
}

/// Whether `cluster`, one character as a reader sees it, is an emoji.
fn is_emoji_cluster(cluster: &str) -> bool {
    let Some(first) = cluster.chars().next() else { return false };
    match first {
        '0'..='9' | '#' | '*' => return cluster.contains(EMOJI_STYLE) && cluster.contains(KEYCAP),
        '©' | '®' | '\u{203c}'..='\u{3299}' | '\u{1f000}'.. => {}
        // A letter with a stray selector or skin tone after it is still a letter.
        _ => return false,
    }
    !cluster.contains(TEXT_STYLE) && cluster.chars().any(|c| c == EMOJI_STYLE || is_emoji(c))
}

/// Where `text`'s emoji are, neighbours together.
pub fn emoji(text: &str) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    // Most text has none: say so without going through it by cluster.
    if text.is_ascii() || !text.chars().any(|c| c == EMOJI_STYLE || is_emoji(c)) {
        return found;
    }
    for (at, cluster) in text.grapheme_indices(true) {
        if !is_emoji_cluster(cluster) {
            continue;
        }
        let end = at + cluster.len();
        match found.last_mut() {
            Some(last) if last.end == at => last.end = end,
            _ => found.push(at..end),
        }
    }
    found
}

/// Set the emoji in `text`, a paragraph `list` is the attributes of, in the emoji
/// font. Their size, colour and spacing stay; weight and slant go, since the font
/// comes in one style. To be done last, once `list` has all its spans.
pub fn style_emoji(text: &str, list: &mut AttrsList) {
    for range in emoji(text) {
        // Each part as its own span has it: a run's size, say.
        let mut parts: Vec<(Range<usize>, AttrsOwned)> = Vec::new();
        for (i, _) in text[range.clone()].grapheme_indices(true) {
            let at = range.start + i;
            let attrs = AttrsOwned::new(&list.get_span(at));
            match parts.last_mut() {
                Some((part, same)) if *same == attrs => part.end = range.end,
                last => {
                    if let Some((part, _)) = last {
                        part.end = at;
                    }
                    parts.push((at..range.end, attrs));
                }
            }
        }
        for (part, attrs) in parts {
            let attrs = attrs.as_attrs().family(Family::Name(EMOJI_FAMILY));
            list.add_span(part, &attrs.weight(Weight::NORMAL).style(Style::Normal));
        }
    }
}

/// `text`'s attributes, a paragraph all in `attrs`: its emoji in the emoji font.
pub fn attrs_list(text: &str, attrs: &Attrs) -> AttrsList {
    let mut list = AttrsList::new(attrs);
    style_emoji(text, &mut list);
    list
}

/// [`Buffer::set_text`], with emoji in the emoji font.
pub fn set_text(buffer: &mut Buffer, text: &str, attrs: &Attrs, align: Option<Align>) {
    buffer.set_text(text, attrs, Shaping::Advanced, align);
    style_buffer(buffer);
}

/// Set the emoji in `buffer`'s text in the emoji font.
pub fn style_buffer(buffer: &mut Buffer) {
    for line in &mut buffer.lines {
        if emoji(line.text()).is_empty() {
            continue;
        }
        let mut list = line.attrs_list().clone();
        style_emoji(line.text(), &mut list);
        line.set_attrs_list(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::{Color, FontSystem, Metrics, SwashCache, SwashContent};

    /// Each glyph of `text`: its family, glyph and piece of the text.
    fn shape(fonts: &mut FontSystem, text: &str, attrs: &Attrs) -> Vec<(String, u16, String)> {
        let mut buffer = Buffer::new(fonts, Metrics::new(16.0, 20.0));
        set_text(&mut buffer, text, attrs, None);
        buffer.shape_until_scroll(fonts, false);
        let glyphs = buffer.layout_runs().flat_map(|r| {
            r.glyphs
                .iter()
                .map(|g| (g.font_id, g.glyph_id, r.text[g.start..g.end].to_owned()))
                .collect::<Vec<_>>()
        });
        glyphs.map(|(id, g, t)| (fonts.db().face(id).unwrap().families[0].0.clone(), g, t)).collect()
    }

    /// With only the built-in fonts, and with this machine's too, which may have
    /// other emoji (a Mac's) or outlines for some (DejaVu Sans, on Linux).
    fn systems() -> [FontSystem; 2] {
        [crate::ui_only(), crate::system()]
    }

    #[test]
    fn an_emoji_is_one_glyph_of_the_emoji_font_in_any_text() {
        // Chat's reactions, a skin tone, a family, a flag, a keycap, a flag made of
        // tags, and a heart on fire.
        let all = ["👍", "❤️", "😂", "🎉", "👋🏽", "✌🏽", "👨‍👩‍👧", "🇳🇿", "1️⃣", "🏴󠁧󠁢󠁥󠁮󠁧󠁿", "❤️‍🔥", "⭐", "™️"];
        let plain = Attrs::new().family(Family::SansSerif);
        for mut fonts in systems() {
            for attrs in [
                plain.clone(),
                plain.clone().weight(Weight::BOLD),
                plain.clone().style(Style::Italic),
                plain.clone().family(Family::Monospace),
                plain.clone().family(Family::Name(crate::ARIAL_FAMILY)).weight(Weight::BOLD),
            ] {
                for e in all {
                    let found = shape(&mut fonts, e, &attrs);
                    assert_eq!(found.len(), 1, "{e} {attrs:?}: {found:?}");
                    assert_eq!((found[0].0.as_str(), found[0].2.as_str()), (EMOJI_FAMILY, e), "{attrs:?}");
                    assert_ne!(found[0].1, 0, "{e}");
                }
            }
        }
    }

    #[test]
    fn symbols_and_digits_stay_in_the_texts_font() {
        for mut fonts in systems() {
            for (family, name, text) in [
                (Family::SansSerif, crate::UI_FAMILY, "0123456789#*©®™✓▶☀★☆♥♪⚠↩❤←→"),
                (Family::Monospace, crate::MONO_FAMILY, "0123456789#*©®™↗↔"),
            ] {
                for (found, glyph, piece) in shape(&mut fonts, text, &Attrs::new().family(family)) {
                    assert_eq!((found.as_str(), glyph != 0), (name, true), "{piece}");
                }
            }
        }
    }

    #[test]
    fn text_in_a_missing_family_takes_nothing_from_the_emoji_font() {
        for mut fonts in systems() {
            for family in [Family::Serif, Family::Name("Not A Font")] {
                let found = shape(&mut fonts, "Order 10 # *", &Attrs::new().family(family));
                assert!(found.iter().all(|f| f.0 != EMOJI_FAMILY && f.1 != 0), "{family:?}: {found:?}");
            }
        }
    }

    #[test]
    fn emoji_are_found_by_how_they_are_to_look() {
        for text in ["", "Plain", "naïve 中文", "❤ ☀ ▶ ☑", "👍\u{fe0e}", "1\u{fe0f}", "é\u{fe0f}", "🀀🂡"]
        {
            assert_eq!(emoji(text), [], "{text}");
        }
        assert_eq!(emoji("a👍❤️b ©️"), [1..11, 13..18]);
    }

    /// The table has the emoji the font has: update it with the font.
    #[test]
    fn the_table_and_the_font_agree() {
        let mut fonts = crate::ui_only();
        let id = fonts.db().faces().find(|f| f.families[0].0 == EMOJI_FAMILY).unwrap().id;
        let font = fonts.get_font(id, Weight::NORMAL).unwrap();
        let charmap = font.as_swash().charmap();
        for c in (0x203c..0x20000).filter_map(char::from_u32) {
            let has = charmap.map(c) != 0;
            assert!(has || !is_emoji(c), "the font lacks {:x}", c as u32);
            assert!(!has || is_emoji(c) || (c as u32) < 0x10000, "the table lacks {:x}", c as u32);
        }
    }

    #[test]
    fn a_span_keeps_its_size_and_colour_and_its_neighbours_their_font() {
        let base = Attrs::new().family(Family::SansSerif);
        let mut list = AttrsList::new(&base);
        let red = Color::rgb(255, 0, 0);
        list.add_span(4..8, &base.clone().color(red).weight(Weight::BOLD).metrics(Metrics::new(40.0, 52.0)));
        // Two emoji side by side, the second in its own span.
        style_emoji("👍👍x", &mut list);
        assert_eq!((list.get_span(0).family, list.get_span(0).color_opt), (Family::Name(EMOJI_FAMILY), None));
        let second = list.get_span(4);
        assert_eq!((second.family, second.weight), (Family::Name(EMOJI_FAMILY), Weight::NORMAL));
        assert_eq!(
            (second.color_opt, second.metrics_opt),
            (Some(red), Some(Metrics::new(40.0, 52.0).into()))
        );
        assert_eq!(list.get_span(8), base);
    }

    #[test]
    fn emoji_draw_in_colour() {
        let mut fonts = crate::ui_only();
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(32.0, 40.0));
        set_text(&mut buffer, "😂", &Attrs::new(), None);
        buffer.shape_until_scroll(&mut fonts, false);
        let glyph = buffer.layout_runs().next().unwrap().glyphs[0].physical((0.0, 0.0), 1.0);
        let image = SwashCache::new().get_image_uncached(&mut fonts, glyph.cache_key).unwrap();
        assert_eq!(image.content, SwashContent::Color);
        assert!(image.placement.width > 30 && image.placement.height > 30, "{:?}", image.placement);
        assert!(image.data.chunks(4).any(|p| p[3] == 255 && p[0] > 200 && p[2] < 100), "yellow");
    }
}
