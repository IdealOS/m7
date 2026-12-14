//! CSS transitions as a style sheet writes them: how long a widget's colours
//! take to fade when its state changes (hovered, pressed, focused, ...), and how.
//!
//! ```css
//! button       { transition: background-color 200ms ease-in-out, color 80ms; }
//! button:hover { transition-duration: 300ms; }
//! .instant     { transition: none; }
//! ```
//!
//! As in CSS, a change takes the transition of the style it changes *to*: a
//! `:hover` rule's says how the hover comes in, the plain rule's how it goes.
//! A property the list doesn't name snaps.
//!
//! What it reads: `transition` (a comma-separated list, each item a property,
//! a duration, a timing function and a delay, any of them left out, in any
//! order), and its longhands `transition-property`, `transition-duration`,
//! `transition-timing-function` and `transition-delay`, whose lists pair up as
//! CSS pairs them (a shorter list repeats). What the longhands leave out is
//! CSS's initial value: `all`, `0s`, `ease`.
//!
//! - Properties: the colours the compositor fades: `color`, `background`
//!   (its colour and gradient), `background-color`, `background-image`,
//!   `border-color`, `border-image` (a gradient border's colours),
//!   `accent-color`; `box-shadow` (its offsets, blur and spread move, and its
//!   colour fades; from or to none it fades from or to a clear copy), and
//!   `text-shadow` and `text-outline` the same way; and `all` or `none`.
//! - Durations: `ms` or `s` (or a bare `0`), up to [`anim::MAX_DURATION`].
//! - Timing functions: `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`.
//! - Delays: only `0`.
//!
//! What it doesn't, each with a message that says so: other properties,
//! `cubic-bezier()`, `steps()` and the other step keywords, delays, and
//! `transition-behavior`.
//!
//! Where no rule sets a transition, a node's colours fade as they always have
//! ([`anim::STATE_FADE`], ease-out). With reduce motion on nothing fades,
//! whatever a sheet says, and a theme switch or a live edit of the system sheet
//! keeps its own timing.

use std::sync::Arc;
use std::time::Duration;

use crate::anim::{self, Ease, StyleColor};

/// A property a transition names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    All,
    /// `color`.
    Color,
    /// `background`: both its colour and its gradient.
    Background,
    /// `background-color`.
    BackgroundColor,
    /// `background-image`.
    BackgroundImage,
    /// `border-color`.
    BorderColor,
    /// `border-image`: a gradient border's colours.
    BorderImage,
    /// `accent-color`.
    AccentColor,
    /// `box-shadow`: its offsets, blur, spread and colour.
    BoxShadow,
    /// `text-shadow`, the same.
    TextShadow,
    /// `text-outline`: its widths and colours.
    TextOutline,
}

impl Property {
    /// Whether it names `channel`.
    fn covers(self, channel: StyleColor) -> bool {
        use StyleColor as C;
        match self {
            Property::All => true,
            Property::Color => channel == C::Color,
            Property::Background => matches!(channel, C::Background | C::Image),
            Property::BackgroundColor => channel == C::Background,
            Property::BackgroundImage => channel == C::Image,
            Property::BorderColor => channel == C::Border,
            Property::BorderImage => channel == C::BorderImage,
            Property::AccentColor => channel == C::Accent,
            Property::BoxShadow => channel == C::Shadow,
            Property::TextShadow => channel == C::TextShadow,
            Property::TextOutline => channel == C::TextOutline,
        }
    }

    fn parse(word: &str) -> Option<Property> {
        Some(match word.to_ascii_lowercase().as_str() {
            "all" => Property::All,
            "color" => Property::Color,
            "background" => Property::Background,
            "background-color" => Property::BackgroundColor,
            "background-image" => Property::BackgroundImage,
            "border-color" => Property::BorderColor,
            "border-image" | "border-image-source" => Property::BorderImage,
            "accent-color" => Property::AccentColor,
            "box-shadow" => Property::BoxShadow,
            "text-shadow" => Property::TextShadow,
            "text-outline" => Property::TextOutline,
            _ => return None,
        })
    }
}

/// What the property list says: these properties, or `none`.
const PROPERTIES: &str = "only colours and shadows fade: color, background, background-color, \
     background-image, border-color, border-image, accent-color, box-shadow, text-shadow, \
     text-outline, all or none";

/// A node's computed transition: its three lists, paired up as CSS pairs them.
/// `properties` empty is `transition-property: none`.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub properties: Arc<[Property]>,
    pub durations: Arc<[Duration]>,
    pub eases: Arc<[Ease]>,
    /// Whether the rule that last set it asked for `:pressed`, so a press
    /// fades too. Without one a press shows at once, as feedback should.
    pub on_press: bool,
}

impl Default for Transition {
    /// CSS's initial values: `all 0s ease`.
    fn default() -> Transition {
        Transition {
            properties: Arc::from([Property::All]),
            durations: Arc::from([Duration::ZERO]),
            eases: Arc::from([Ease::Out]),
            on_press: false,
        }
    }
}

impl Transition {
    /// How `channel` fades: the last item that names it, its duration and
    /// timing function. `None` if no item does, so it snaps.
    pub fn fade(&self, channel: StyleColor) -> Option<(Duration, Ease)> {
        let i = self.properties.iter().rposition(|p| p.covers(channel))?;
        let at = |n: usize| i % n.max(1);
        let duration = self.durations.get(at(self.durations.len())).copied().unwrap_or_default();
        let ease = self.eases.get(at(self.eases.len())).copied().unwrap_or(Ease::Out);
        Some((duration, ease))
    }
}

/// One declaration's worth of a transition: what it sets, the rest left as it
/// was.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Set {
    pub properties: Option<Arc<[Property]>>,
    pub durations: Option<Arc<[Duration]>>,
    pub eases: Option<Arc<[Ease]>>,
}

impl Set {
    /// `t` with what this sets.
    pub fn apply(&self, t: &mut Transition) {
        if let Some(p) = &self.properties {
            t.properties = p.clone();
        }
        if let Some(d) = &self.durations {
            t.durations = d.clone();
        }
        if let Some(e) = &self.eases {
            t.eases = e.clone();
        }
    }
}

/// The `transition` shorthand: each item's property (`all` if it leaves it
/// out), duration (`0s`) and timing function (`ease`). As in CSS, `none` may
/// only stand alone.
pub fn shorthand(text: &str) -> Result<Set, String> {
    let (mut properties, mut durations, mut eases) = (Vec::new(), Vec::new(), Vec::new());
    let items = list(text)?;
    for item in &items {
        let (mut property, mut duration, mut ease) = (None, None, None);
        for word in item.split_whitespace() {
            if let Some(d) = time(word)? {
                if duration.is_none() {
                    duration = Some(d);
                } else {
                    delay(word)?;
                }
            } else if let Some(e) = timing(word)? {
                if ease.replace(e).is_some() {
                    return Err(format!("{item:?}: two timing functions"));
                }
            } else if word.eq_ignore_ascii_case("none") {
                if items.len() > 1 {
                    return Err("`none` can't be one of several transitions".to_owned());
                }
                if property.replace(None).is_some() {
                    return Err(format!("{item:?}: two properties"));
                }
            } else {
                let p = Property::parse(word).ok_or_else(|| format!("{word:?}: {PROPERTIES}"))?;
                if property.replace(Some(p)).is_some() {
                    return Err(format!("{item:?}: two properties"));
                }
            }
        }
        match property {
            Some(None) => {}
            Some(Some(p)) => properties.push(p),
            None => properties.push(Property::All),
        }
        durations.push(duration.unwrap_or_default());
        eases.push(ease.unwrap_or(Ease::Out));
    }
    Ok(Set {
        properties: Some(properties.into()),
        durations: Some(durations.into()),
        eases: Some(eases.into()),
    })
}

/// `transition-property`: `none`, or a list of properties.
pub fn properties(text: &str) -> Result<Set, String> {
    let items = list(text)?;
    if let [one] = items.as_slice()
        && one.eq_ignore_ascii_case("none")
    {
        return Ok(Set { properties: Some(Arc::from([])), ..Set::default() });
    }
    let ps: Result<Vec<Property>, String> = items
        .iter()
        .map(|w| match Property::parse(w) {
            Some(p) => Ok(p),
            None if w.eq_ignore_ascii_case("none") => {
                Err("`none` can't be one of several properties".to_owned())
            }
            None => Err(format!("{w:?}: {PROPERTIES}")),
        })
        .collect();
    Ok(Set { properties: Some(ps?.into()), ..Set::default() })
}

/// `transition-duration`: a list of durations.
pub fn durations(text: &str) -> Result<Set, String> {
    let ds: Result<Vec<Duration>, String> =
        list(text)?.iter().map(|w| time(w)?.ok_or_else(|| format!("{w:?}: a duration in ms or s"))).collect();
    Ok(Set { durations: Some(ds?.into()), ..Set::default() })
}

/// `transition-timing-function`: a list of timing functions.
pub fn eases(text: &str) -> Result<Set, String> {
    let es: Result<Vec<Ease>, String> =
        list(text)?.iter().map(|w| timing(w)?.ok_or_else(|| format!("{w:?}: {TIMING}"))).collect();
    Ok(Set { eases: Some(es?.into()), ..Set::default() })
}

/// `transition-delay`: zero only.
pub fn delays(text: &str) -> Result<(), String> {
    for w in list(text)? {
        match time(w)? {
            Some(_) => delay(w)?,
            None => return Err(format!("{w:?}: a duration in ms or s")),
        }
    }
    Ok(())
}

/// The comma-separated items of a list, each one word or more.
fn list(text: &str) -> Result<Vec<&str>, String> {
    let items: Vec<&str> = text.split(',').map(str::trim).collect();
    if items.iter().any(|i| i.is_empty()) {
        return Err(format!("{text:?}: an empty item in the list"));
    }
    Ok(items)
}

/// A delay, which must be 0.
fn delay(word: &str) -> Result<(), String> {
    match time(word)? {
        Some(d) if d.is_zero() => Ok(()),
        _ => Err(format!("{word:?}: transition delays aren't supported")),
    }
}

/// A time in `ms` or `s` (or a bare `0`), capped at [`anim::MAX_DURATION`];
/// `None` if `word` isn't one.
fn time(word: &str) -> Result<Option<Duration>, String> {
    let lower = word.to_ascii_lowercase();
    let (number, scale) = if let Some(n) = lower.strip_suffix("ms") {
        (n, 0.001)
    } else if let Some(n) = lower.strip_suffix('s') {
        (n, 1.0)
    } else if lower == "0" {
        ("0", 1.0)
    } else {
        return Ok(None);
    };
    let Ok(n) = number.parse::<f64>() else { return Ok(None) };
    if !n.is_finite() || n < 0.0 {
        return Err(format!("{word:?}: a duration can't be negative"));
    }
    Ok(Some(Duration::from_secs_f64(n * scale).min(anim::MAX_DURATION)))
}

/// What the timing functions are.
const TIMING: &str = "a timing function: linear, ease, ease-in, ease-out or ease-in-out";

/// A timing function; `None` if `word` isn't one.
fn timing(word: &str) -> Result<Option<Ease>, String> {
    let lower = word.to_ascii_lowercase();
    if lower.starts_with("cubic-bezier(") || lower.starts_with("steps(") || lower.starts_with("linear(") {
        return Err(format!("{word:?}: {TIMING} (no cubic-bezier(), steps() or linear() yet)"));
    }
    if matches!(lower.as_str(), "step-start" | "step-end") {
        return Err(format!("{word:?}: {TIMING} (no steps yet)"));
    }
    Ok(match lower.as_str() {
        "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" => Ease::parse(&lower),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn computed(text: &str) -> Transition {
        let mut t = Transition::default();
        shorthand(text).unwrap().apply(&mut t);
        t
    }

    #[test]
    fn the_shorthand_reads_each_item_in_any_order() {
        let t = computed("background-color 200ms ease-in-out, 0.08s color");
        assert_eq!(&*t.properties, [Property::BackgroundColor, Property::Color]);
        assert_eq!(&*t.durations, [ms(200), ms(80)]);
        assert_eq!(&*t.eases, [Ease::InOut, Ease::Out]);
        assert_eq!(t.fade(StyleColor::Background), Some((ms(200), Ease::InOut)));
        assert_eq!(t.fade(StyleColor::Color), Some((ms(80), Ease::Out)));
        assert_eq!(t.fade(StyleColor::Border), None, "a property it doesn't name snaps");
    }

    #[test]
    fn a_bare_duration_is_every_colour_and_none_is_none() {
        let t = computed("300ms linear");
        for c in [StyleColor::Color, StyleColor::Background, StyleColor::Border, StyleColor::Image] {
            assert_eq!(t.fade(c), Some((ms(300), Ease::Linear)));
        }
        let none = computed("none");
        assert_eq!(none.fade(StyleColor::Background), None);
        assert!(shorthand("none, color 1s").is_err());
    }

    #[test]
    fn background_covers_its_gradient_and_the_last_item_wins() {
        let t = computed("all 100ms, background 400ms");
        assert_eq!(t.fade(StyleColor::Image).map(|f| f.0), Some(ms(400)));
        assert_eq!(t.fade(StyleColor::Background).map(|f| f.0), Some(ms(400)));
        assert_eq!(t.fade(StyleColor::Color).map(|f| f.0), Some(ms(100)));
    }

    #[test]
    fn longhands_pair_up_as_css_repeats_lists() {
        let mut t = Transition::default();
        properties("color, background-color, border-color").unwrap().apply(&mut t);
        durations("100ms, 200ms").unwrap().apply(&mut t);
        eases("ease-in").unwrap().apply(&mut t);
        assert_eq!(t.fade(StyleColor::Color), Some((ms(100), Ease::In)));
        assert_eq!(t.fade(StyleColor::Background), Some((ms(200), Ease::In)));
        assert_eq!(t.fade(StyleColor::Border), Some((ms(100), Ease::In)), "the durations repeat");
        let mut none = Transition::default();
        properties("none").unwrap().apply(&mut none);
        assert_eq!(none.fade(StyleColor::Color), None);
    }

    #[test]
    fn what_isnt_supported_says_so() {
        let err = |r: Result<Set, String>| r.unwrap_err();
        assert!(err(shorthand("opacity 1s")).contains("only colours and shadows fade"));
        assert!(err(shorthand("color 1s cubic-bezier(0.1,0.7,1,0.1)")).contains("cubic-bezier"));
        assert!(err(shorthand("color 1s 200ms")).contains("delays"));
        assert!(err(shorthand("color 1s ease ease-in")).contains("two timing"));
        assert!(err(shorthand("color -1s")).contains("negative"));
        assert!(err(durations("fast")).contains("duration"));
        assert!(err(eases("bouncy")).contains("timing function"));
        assert!(delays("0s").is_ok() && delays("1s").is_err());
        assert!(shorthand("color 1s 0s").is_ok(), "a zero delay is fine");
    }

    #[test]
    fn box_shadow_is_named_or_all_covers_it() {
        assert_eq!(computed("box-shadow 250ms ease-in").fade(StyleColor::Shadow), Some((ms(250), Ease::In)));
        assert_eq!(computed("all 90ms").fade(StyleColor::Shadow).map(|f| f.0), Some(ms(90)));
        assert_eq!(computed("background 90ms").fade(StyleColor::Shadow), None, "it snaps");
        assert_eq!(computed("color 1s, box-shadow 2s").fade(StyleColor::Color).map(|f| f.0), Some(ms(1000)));
        // And text's, each on its own.
        let text = computed("text-shadow 300ms, text-outline 50ms linear");
        assert_eq!(text.fade(StyleColor::TextShadow).map(|f| f.0), Some(ms(300)));
        assert_eq!(text.fade(StyleColor::TextOutline).map(|f| f.0), Some(ms(50)));
        assert_eq!(text.fade(StyleColor::Shadow), None, "box-shadow isn't named");
        assert_eq!(computed("all 90ms").fade(StyleColor::TextOutline).map(|f| f.0), Some(ms(90)));
    }

    #[test]
    fn durations_are_capped() {
        assert_eq!(computed("color 60s").fade(StyleColor::Color).map(|f| f.0), Some(anim::MAX_DURATION));
    }
}
