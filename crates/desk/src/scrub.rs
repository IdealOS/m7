//! Dragging across a number to change it: a text field with a `scrub` prop,
//! `{"step": 1, "min": 0, "max": 100}` (each may be left out), holds a number,
//! maybe with its unit after it (`1.5rem`). Pressed and moved sideways, it goes
//! up and down by steps; Up and Down do the same while it has the focus. Its app
//! hears each number as a `scrub` event, besides the `change` any edit sends.
//! Pressed and let go where it is, it's a text field like any other.

use protocol::{NodeId, Props};
use serde_json::Value;

use crate::scene::num;

/// How far the pointer moves before a press becomes a drag; less is a click.
const START: f32 = 3.0;
/// How far it moves for each step.
const PER_STEP: f32 = 4.0;

/// A text field's number held, then dragged.
#[derive(Debug, Clone, PartialEq)]
pub struct Scrub {
    pub node: NodeId,
    /// Where the pointer went down, in the field's own coordinates.
    pub from: (f32, f32),
    /// The text then.
    pub text: String,
    /// Whether it has moved far enough to be a drag.
    pub active: bool,
}

impl Scrub {
    /// The text with the pointer at `x`, or None while it's still a click.
    pub fn drag(&mut self, props: &Props, x: f32) -> Option<String> {
        let dx = x - self.from.0;
        self.active |= dx.abs() > START;
        if !self.active {
            return None;
        }
        stepped(props, &self.text, (dx / PER_STEP).trunc())
    }
}

/// Whether a field with these props has a number to drag, with `text` in it.
pub fn scrubs(props: &Props, text: &str) -> bool {
    props.get("scrub").is_some_and(Value::is_object) && split(text).is_some()
}

/// `text`, a number and its unit, moved by `steps` of the field's step and kept
/// within its range.
pub fn stepped(props: &Props, text: &str, steps: f32) -> Option<String> {
    let range = props.get("scrub")?.as_object()?;
    let (n, unit) = split(text)?;
    let step = num(range, "step", 1.0) as f64;
    let step = if step > 0.0 { step } else { 1.0 };
    let to = n + steps as f64 * step;
    let to = to.max(num(range, "min", f32::MIN) as f64).min(num(range, "max", f32::MAX) as f64);
    // To a thousandth, so tenths add up to what they say. (Adding 0 makes a -0 0.)
    let to = (to * 1000.0).round() / 1000.0 + 0.0;
    Some(format!("{to}{unit}"))
}

/// A number and what's after it, if that's nothing but a unit.
fn split(text: &str) -> Option<(f64, &str)> {
    let text = text.trim();
    let end = text.find(|c: char| !matches!(c, '0'..='9' | '.' | '-' | '+')).unwrap_or(text.len());
    let (n, unit) = text.split_at(end);
    let n = n.parse::<f64>().ok().filter(|n| n.is_finite())?;
    unit.chars().all(|c| c.is_ascii_alphabetic() || c == '%').then_some((n, unit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(v: Value) -> Props {
        serde_json::from_value(json!({ "scrub": v })).unwrap()
    }

    #[test]
    fn numbers_step_within_their_range_and_keep_their_unit() {
        let p = props(json!({"min": 0, "max": 20}));
        assert_eq!(stepped(&p, "6px", 3.0).as_deref(), Some("9px"));
        assert_eq!(stepped(&p, " 6 ", -9.0).as_deref(), Some("0"));
        assert_eq!(stepped(&p, "19", 9.0).as_deref(), Some("20"));
        let tenths = props(json!({"step": 0.1}));
        assert_eq!(stepped(&tenths, "0.7rem", 1.0).as_deref(), Some("0.8rem"));
        assert_eq!(stepped(&tenths, "-0.1", 1.0).as_deref(), Some("0"));
        assert_eq!(
            stepped(&props(json!({"step": 0})), "1", 1.0).as_deref(),
            Some("2"),
            "a step of none is 1"
        );
    }

    #[test]
    fn only_a_number_scrubs() {
        let p = props(json!({}));
        assert!(scrubs(&p, "6px") && scrubs(&p, "-1.5rem") && scrubs(&p, "50%"));
        for text in ["", "px", "var(--radius)", "6px 4px", "1-2", "calc(1px + 2px)"] {
            assert!(!scrubs(&p, text), "{text:?}");
        }
        assert!(!scrubs(&Props::new(), "6px"), "and only where its app says so");
    }
}
