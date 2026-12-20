//! How many emails use each HTML or CSS feature the renderer leaves out: a
//! tally of counts and nothing else, kept so the renderer's next features
//! can follow what this mailbox actually loses (`osctl mail css` reads it).
//!
//! The worker reports what each new email's HTML lost (the census
//! `simplehtml` takes as it normalizes). Each thing is counted once per email,
//! by a name from the fixed lists here: a property, function, unit, keyword
//! or element that isn't on them is counted only as "other". So what's kept
//! is the same whatever an email says. No property or value of its own (which
//! a sender chooses, and could spell words with), no subject, sender, text,
//! HTML or message id is ever stored: one document of type [`TALLY`], holding
//! when counting began, how many emails were counted, and a count for each
//! feature name.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use simplehtml::Dropped;

use crate::docs::{Docs, Result};
use crate::sync::now_ms;

/// The one document the tally is kept in.
pub const TALLY: &str = "MailCssTally";

/// The most features one email counts towards: any past these are left out.
pub const MOST_PER_EMAIL: usize = 128;

/// CSS properties the renderer may not read, by their standard names
/// (vendor-prefixed ones count as their unprefixed name, kept with their
/// prefix): one an email uses that isn't here is counted as "other".
const PROPERTIES: &[&str] = &[
    "accent-color",
    "align-content",
    "align-items",
    "align-self",
    "all",
    "animation",
    "animation-delay",
    "animation-direction",
    "animation-duration",
    "animation-fill-mode",
    "animation-iteration-count",
    "animation-name",
    "animation-play-state",
    "animation-timing-function",
    "appearance",
    "aspect-ratio",
    "backdrop-filter",
    "backface-visibility",
    "background",
    "background-attachment",
    "background-blend-mode",
    "background-clip",
    "background-color",
    "background-image",
    "background-origin",
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-repeat",
    "background-size",
    "block-size",
    "border",
    "border-block",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-color",
    "border-image",
    "border-inline",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-spacing",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-style",
    "border-top-width",
    "border-width",
    "bottom",
    "box-decoration-break",
    "box-shadow",
    "box-sizing",
    "break-after",
    "break-before",
    "break-inside",
    "caption-side",
    "caret-color",
    "clear",
    "clip",
    "clip-path",
    "color",
    "color-scheme",
    "column-count",
    "column-gap",
    "column-rule",
    "column-span",
    "column-width",
    "columns",
    "contain",
    "content",
    "counter-increment",
    "counter-reset",
    "cursor",
    "direction",
    "display",
    "empty-cells",
    "filter",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font",
    "font-family",
    "font-feature-settings",
    "font-kerning",
    "font-size",
    "font-size-adjust",
    "font-smoothing",
    "font-stretch",
    "font-style",
    "font-variant",
    "font-variant-ligatures",
    "font-variant-numeric",
    "font-weight",
    "gap",
    "grid",
    "grid-area",
    "grid-auto-columns",
    "grid-auto-flow",
    "grid-auto-rows",
    "grid-column",
    "grid-column-end",
    "grid-column-gap",
    "grid-column-start",
    "grid-gap",
    "grid-row",
    "grid-row-end",
    "grid-row-gap",
    "grid-row-start",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "hyphens",
    "image-rendering",
    "inline-size",
    "inset",
    "isolation",
    "justify-content",
    "justify-items",
    "justify-self",
    "left",
    "letter-spacing",
    "line-break",
    "line-clamp",
    "line-height",
    "list-style",
    "list-style-image",
    "list-style-position",
    "list-style-type",
    "margin",
    "margin-block",
    "margin-bottom",
    "margin-inline",
    "margin-left",
    "margin-right",
    "margin-top",
    "mask",
    "mask-image",
    "max-block-size",
    "max-height",
    "max-inline-size",
    "max-width",
    "min-block-size",
    "min-height",
    "min-inline-size",
    "min-width",
    "mix-blend-mode",
    "object-fit",
    "object-position",
    "opacity",
    "order",
    "orphans",
    "outline",
    "outline-color",
    "outline-offset",
    "outline-style",
    "outline-width",
    "overflow",
    "overflow-wrap",
    "overflow-x",
    "overflow-y",
    "padding",
    "padding-block",
    "padding-bottom",
    "padding-inline",
    "padding-left",
    "padding-right",
    "padding-top",
    "page-break-after",
    "page-break-before",
    "page-break-inside",
    "perspective",
    "place-content",
    "place-items",
    "pointer-events",
    "position",
    "print-color-adjust",
    "quotes",
    "resize",
    "right",
    "rotate",
    "row-gap",
    "scale",
    "scroll-behavior",
    "shape-outside",
    "speak",
    "supported-color-schemes",
    "tab-size",
    "table-layout",
    "text-align",
    "text-align-last",
    "text-decoration",
    "text-decoration-color",
    "text-decoration-line",
    "text-decoration-skip",
    "text-decoration-style",
    "text-decoration-thickness",
    "text-emphasis",
    "text-indent",
    "text-justify",
    "text-orientation",
    "text-overflow",
    "text-rendering",
    "text-shadow",
    "text-size-adjust",
    "text-transform",
    "text-underline-offset",
    "text-underline-position",
    "top",
    "touch-action",
    "transform",
    "transform-origin",
    "transform-style",
    "transition",
    "transition-delay",
    "transition-duration",
    "transition-property",
    "transition-timing-function",
    "translate",
    "unicode-bidi",
    "user-select",
    "vertical-align",
    "visibility",
    "white-space",
    "widows",
    "width",
    "will-change",
    "word-break",
    "word-spacing",
    "word-wrap",
    "writing-mode",
    "z-index",
    "zoom",
    "interpolation-mode",
    "tap-highlight-color",
    "text-fill-color",
    "text-stroke",
    "box-orient",
    "box-flex",
    "box-pack",
    "box-align",
    "osx-font-smoothing",
];

/// Outlook's own properties (`mso-…`), and premailer's (`-premailer-…`),
/// common in mail: others of theirs are counted as "other".
const MAIL_PROPERTIES: &[&str] = &[
    "mso-hide",
    "mso-table-lspace",
    "mso-table-rspace",
    "mso-line-height-rule",
    "mso-padding-alt",
    "mso-margin-top-alt",
    "mso-margin-bottom-alt",
    "mso-text-raise",
    "mso-height-rule",
    "mso-ansi-font-size",
    "mso-bidi-font-size",
    "mso-font-width",
    "mso-style-priority",
    "mso-border-alt",
    "mso-cellspacing",
    "mso-element",
    "mso-fareast-font-family",
    "mso-ascii-font-family",
    "mso-hansi-font-family",
    "mso-bidi-font-family",
    "mso-color-alt",
    "mso-shading",
    "mso-border-shadow",
    "mso-generic-font-family",
    "mso-font-alt",
    "mso-line-height-alt",
    "mso-padding-top-alt",
    "mso-padding-bottom-alt",
    "mso-table-layout-alt",
    "mso-yfti-tbllook",
    "mso-style-type",
    "mso-style-name",
    "mso-hyphenate",
    "mso-pagination",
    "-premailer-cellpadding",
    "-premailer-cellspacing",
    "-premailer-width",
    "-premailer-height",
];

const PREFIXES: &[&str] = &["-webkit-", "-moz-", "-ms-", "-o-"];

/// CSS functions a value may be (`calc()`).
const FUNCTIONS: &[&str] = &[
    "calc",
    "min",
    "max",
    "clamp",
    "var",
    "env",
    "attr",
    "url",
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "color-mix",
    "light-dark",
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "image-set",
    "repeat",
    "minmax",
    "fit-content",
    "translate",
    "translatex",
    "translatey",
    "rotate",
    "scale",
    "matrix",
    "skew",
    "cubic-bezier",
    "steps",
    "counter",
    "local",
    "format",
    "blur",
    "drop-shadow",
    "brightness",
    "grayscale",
    "-webkit-linear-gradient",
    "-webkit-gradient",
    "-moz-linear-gradient",
    "expression",
];

/// Units a number may have (`<number>px`); none is the empty string.
const UNITS: &[&str] = &[
    "", "px", "%", "em", "rem", "ex", "ch", "pt", "pc", "in", "cm", "mm", "q", "vw", "vh", "vmin", "vmax",
    "dvh", "svh", "lvh", "fr", "deg", "rad", "turn", "s", "ms", "dpi", "x",
];

/// CSS keywords a value may be.
const KEYWORDS: &[&str] = &[
    "auto",
    "none",
    "normal",
    "inherit",
    "initial",
    "unset",
    "revert",
    "!important",
    "block",
    "inline",
    "inline-block",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "table",
    "inline-table",
    "table-cell",
    "table-row",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-column",
    "table-column-group",
    "table-caption",
    "list-item",
    "contents",
    "flow-root",
    "run-in",
    "hidden",
    "visible",
    "scroll",
    "clip",
    "fixed",
    "absolute",
    "relative",
    "static",
    "sticky",
    // An offset far enough out to hide a box (simplehtml::style::unread_value_class).
    "<off-screen>",
    "left",
    "right",
    "center",
    "top",
    "bottom",
    "middle",
    "baseline",
    "sub",
    "super",
    "text-top",
    "text-bottom",
    "justify",
    "start",
    "end",
    "bold",
    "bolder",
    "lighter",
    "italic",
    "oblique",
    "small-caps",
    "uppercase",
    "lowercase",
    "capitalize",
    "nowrap",
    "pre",
    "pre-wrap",
    "pre-line",
    "break-spaces",
    "solid",
    "dashed",
    "dotted",
    "double",
    "groove",
    "ridge",
    "inset",
    "outset",
    "wavy",
    "underline",
    "overline",
    "line-through",
    "blink",
    "transparent",
    "currentcolor",
    "medium",
    "thin",
    "thick",
    "small",
    "large",
    "x-small",
    "x-large",
    "xx-small",
    "xx-large",
    "smaller",
    "larger",
    "cover",
    "contain",
    "repeat",
    "no-repeat",
    "repeat-x",
    "repeat-y",
    "space",
    "round",
    "collapse",
    "separate",
    "ltr",
    "rtl",
    "disc",
    "circle",
    "square",
    "decimal",
    "lower-alpha",
    "upper-alpha",
    "lower-roman",
    "upper-roman",
    "outside",
    "inside",
    "break-word",
    "break-all",
    "keep-all",
    "anywhere",
    "max-content",
    "min-content",
    "fit-content",
    "stretch",
    "space-between",
    "space-around",
    "space-evenly",
    "row",
    "column",
    "wrap",
    "border-box",
    "content-box",
    "padding-box",
    "both",
    "pointer",
    "default",
    "always",
    "avoid",
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "antialiased",
    "subpixel-antialiased",
    "grayscale",
    "optimizelegibility",
    "bicubic",
    "exactly",
    "at-least",
    "all",
    "only",
    "light",
    "dark",
];

/// Elements whose content isn't shown, or is shown only as a card.
const ELEMENTS: &[&str] = &[
    "form", "input", "button", "select", "textarea", "option", "label", "fieldset", "legend", "iframe",
    "frame", "frameset", "object", "embed", "applet", "svg", "math", "canvas", "video", "audio", "source",
    "track", "picture", "map", "area", "dialog", "template", "slot", "portal", "noscript", "script", "meter",
    "progress", "output", "datalist", "details", "summary", "marquee",
];

fn listed(list: &[&str], name: &str) -> bool {
    list.contains(&name)
}

/// A property as it's counted: its name, if it's a known one (prefixed or
/// not), or None.
fn property(name: &str) -> Option<String> {
    let name = name.trim().to_ascii_lowercase();
    let known = listed(PROPERTIES, &name)
        || listed(MAIL_PROPERTIES, &name)
        || PREFIXES.iter().any(|p| name.strip_prefix(p).is_some_and(|rest| listed(PROPERTIES, rest)));
    known.then_some(name)
}

/// A value's class (see `simplehtml::style::value_class`) as it's counted:
/// a known function, a number with a known unit, or a known keyword; or None.
fn value(class: &str) -> Option<String> {
    let class = class.trim().to_ascii_lowercase();
    let known = if let Some(f) = class.strip_suffix("()") {
        listed(FUNCTIONS, f)
    } else if let Some(unit) = class.strip_prefix("<number>") {
        listed(UNITS, unit)
    } else {
        listed(KEYWORDS, &class)
    };
    known.then_some(class)
}

/// The name `d` is counted by: from the lists here, or "other …".
pub fn feature(d: &Dropped) -> String {
    match d {
        Dropped::Property(p) => match property(p) {
            Some(p) => format!("property `{p}`"),
            None => "property (other)".into(),
        },
        Dropped::Value(p, v) | Dropped::Approximated(p, v) => {
            let approximated = if matches!(d, Dropped::Approximated(..)) { ", approximated" } else { "" };
            // A value the renderer can't use is only reported for a property
            // it reads: one of a fixed set. Checked again, as the worker's
            // word is untrusted.
            let p = p.trim().to_ascii_lowercase();
            if !simplehtml::style::known_property(&p) {
                return "value (other)".into();
            }
            match value(v) {
                Some(v) => format!("value `{p}: {v}`{approximated}"),
                None => format!("value `{p}: (other)`{approximated}"),
            }
        }
        Dropped::UnreadValue(p, v) => {
            // Values of a few properties the renderer doesn't read
            // (positioning), counted to see how mail uses them.
            let p = p.trim().to_ascii_lowercase();
            if !simplehtml::style::UNREAD_COUNTED.contains(&p.as_str()) {
                return "value (other), not read".into();
            }
            match value(v) {
                Some(v) => format!("value `{p}: {v}`, not read"),
                None => format!("value `{p}: (other)`, not read"),
            }
        }
        Dropped::Element(e) => {
            let e = e.trim().to_ascii_lowercase();
            if listed(ELEMENTS, &e) { format!("element `{e}`") } else { "element (other)".into() }
        }
    }
}

/// The features one email's census counts towards: each once, by its
/// counted name, at most [`MOST_PER_EMAIL`].
pub fn features(dropped: &[Dropped]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for d in dropped {
        if out.len() >= MOST_PER_EMAIL {
            break;
        }
        out.insert(feature(d));
    }
    out
}

/// Count one more email, using `features`.
pub async fn count(docs: &impl Docs, features: &BTreeSet<String>) -> Result<()> {
    let q = protocol::db::Query { limit: Some(1), ..crate::sync::query(TALLY, json!({})) };
    let existing = docs.query(q).await?.into_iter().next();
    let Some(doc) = existing else {
        let counts: Map<String, Value> = features.iter().map(|f| (f.clone(), json!(1))).collect();
        let data = json!({"since": now_ms(), "emails": 1, "features": counts});
        docs.create(TALLY, data.as_object().cloned().expect("an object")).await?;
        return Ok(());
    };
    let emails = doc.data.get("emails").and_then(Value::as_u64).unwrap_or(0);
    let had = doc.data.get("features").and_then(Value::as_object);
    // A merge patch: only these features' counts change.
    let counts: Map<String, Value> = features
        .iter()
        .map(|f| (f.clone(), json!(had.and_then(|h| h.get(f)).and_then(Value::as_u64).unwrap_or(0) + 1)))
        .collect();
    let patch = json!({"emails": emails + 1, "features": counts});
    docs.update(&doc.id, patch.as_object().cloned().expect("an object")).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_features_are_counted_by_name() {
        let d = |p: &str| Dropped::Property(p.into());
        assert_eq!(feature(&d("box-shadow")), "property `box-shadow`");
        assert_eq!(feature(&d("-webkit-text-size-adjust")), "property `-webkit-text-size-adjust`");
        assert_eq!(feature(&d("MSO-HIDE")), "property `mso-hide`");
        assert_eq!(feature(&Dropped::Value("width".into(), "calc()".into())), "value `width: calc()`");
        assert_eq!(
            feature(&Dropped::Value("font-size".into(), "<number>vw".into())),
            "value `font-size: <number>vw`"
        );
        assert_eq!(
            feature(&Dropped::Approximated("display".into(), "flex".into())),
            "value `display: flex`, approximated"
        );
        assert_eq!(feature(&Dropped::Element("svg".into())), "element `svg`");
        let u = |p: &str, v: &str| feature(&Dropped::UnreadValue(p.into(), v.into()));
        assert_eq!(u("position", "absolute"), "value `position: absolute`, not read");
        assert_eq!(u("left", "<off-screen>"), "value `left: <off-screen>`, not read");
        assert_eq!(u("top", "<number>px"), "value `top: <number>px`, not read");
    }

    #[test]
    fn what_a_sender_makes_up_is_only_other() {
        // Words a sender could hide in property names, values and elements.
        let secret = "hunter2-meet-at-noon";
        for d in [
            Dropped::Property(secret.into()),
            Dropped::Property(format!("-webkit-{secret}")),
            Dropped::Property(format!("mso-{secret}")),
            Dropped::Value("color".into(), secret.into()),
            Dropped::Value("width".into(), format!("{secret}()")),
            Dropped::Value("width".into(), format!("<number>{secret}")),
            Dropped::Value(secret.into(), "calc()".into()),
            Dropped::Approximated("display".into(), secret.into()),
            Dropped::UnreadValue("position".into(), secret.into()),
            Dropped::UnreadValue(secret.into(), "absolute".into()),
            Dropped::Element(secret.into()),
        ] {
            let f = feature(&d);
            assert!(!f.contains("hunter") && !f.contains("noon"), "{d:?} counted as {f}");
            assert!(f.contains("other"), "{d:?} counted as {f}");
        }
    }

    #[test]
    fn an_email_counts_each_feature_once_and_only_so_many() {
        let same = vec![Dropped::Property("box-shadow".into()); 5];
        assert_eq!(features(&same).len(), 1);
        let many: Vec<Dropped> = PROPERTIES.iter().map(|p| Dropped::Property((*p).into())).collect();
        assert_eq!(features(&many).len(), MOST_PER_EMAIL);
    }
}
