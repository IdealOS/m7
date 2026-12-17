//! Input devices with keys of their own: a keyboard that has its own keymap
//! profile, and a macro pad, whose buttons ask for actions themselves
//! (`docs/keymap.md`).
//!
//! A pad's button is the kernel's number for it, never a chord: it needs no Mod,
//! and can't be taken for typing. A [`Pad`] says what each does, in layers the
//! buttons switch between, everywhere or in one app.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::keymap::{Action, Context, profile_name};

/// The layer a pad starts in, and whose buttons the others go over.
pub const BASE_LAYER: &str = "Base";
/// How [`PadStep::Layer`] is written, before the layer's name.
const SWITCH_LAYER: &str = "switch-layer:";
/// The most a button may ask for.
const MOST_STEPS: usize = 32;

/// One thing a button asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PadStep {
    Action(Action),
    /// Use the pad's layer by this name from now on: `switch-layer:Video`.
    Layer(String),
}

/// What buttons do, by their numbers: each a sequence, done in order.
pub type Buttons = BTreeMap<u32, Vec<PadStep>>;

/// A macro pad's map: its layers, each with its buttons everywhere
/// ([`Context::Global`]) and in apps ([`Context::App`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pad(pub BTreeMap<String, BTreeMap<Context, Buttons>>);

impl Pad {
    /// What button `code` does in `layer` with app `app` on top: the layer's for
    /// that app, or else its own, or else the base layer's in the same order.
    pub fn steps(&self, layer: &str, app: Option<&str>, code: u32) -> Option<&Vec<PadStep>> {
        let contexts = app.map(|a| Context::App(a.to_owned())).into_iter().chain([Context::Global]);
        let contexts: Vec<Context> = contexts.collect();
        [layer, BASE_LAYER]
            .iter()
            .filter_map(|l| self.0.get(*l))
            .find_map(|l| contexts.iter().find_map(|c| l.get(c)?.get(&code)))
    }

    /// Whether a button may switch to `layer`: the base, or one there's a map for.
    pub fn has_layer(&self, layer: &str) -> bool {
        layer == BASE_LAYER || self.0.contains_key(layer)
    }
}

/// What the user set for one device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceKeys {
    /// What it's called, for when it isn't plugged in.
    pub name: String,
    /// The keymap profile its keys use, in place of the one in use for the rest.
    pub profile: Option<String>,
    /// It's a macro pad: its keys are buttons, and type nothing.
    pub pad: Option<Pad>,
}

impl DeviceKeys {
    /// A device's stored value: `{name, profile?, pad?: {layer: {context: {button:
    /// step or [step]}}}}`. What it can't mean is left out, and said in the second part.
    pub fn read(value: &Value) -> (DeviceKeys, Vec<String>) {
        let mut problems = Vec::new();
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let pad = value.get("pad").and_then(Value::as_object).map(|layers| {
            let mut pad = Pad::default();
            for (layer, contexts) in layers {
                if !profile_name(layer) {
                    problems.push(format!("no layer can be called {layer:?}"));
                    continue;
                }
                let read = pad.0.entry(layer.clone()).or_default();
                for (context, buttons) in contexts.as_object().into_iter().flatten() {
                    let context = match context.parse() {
                        Ok(c @ (Context::Global | Context::App(_))) => c,
                        _ => {
                            problems.push(format!("a pad has no buttons for {context:?}"));
                            continue;
                        }
                    };
                    let into = read.entry(context).or_insert_with(Buttons::new);
                    for (code, does) in buttons.as_object().into_iter().flatten() {
                        match code
                            .parse()
                            .map_err(|_| format!("no button {code:?}"))
                            .and_then(|c| Ok((c, steps(does)?)))
                        {
                            Ok((code, steps)) => {
                                into.insert(code, steps);
                            }
                            Err(e) => problems.push(e),
                        }
                    }
                }
            }
            pad
        });
        (DeviceKeys { name: text("name").unwrap_or_default(), profile: text("profile"), pad }, problems)
    }
}

/// What a stored button does.
fn steps(value: &Value) -> Result<Vec<PadStep>, String> {
    let one = |v: &Value| {
        let id = v.as_str().ok_or_else(|| format!("{v} is not an action"))?;
        match id.strip_prefix(SWITCH_LAYER) {
            Some(layer) if profile_name(layer) => Ok(PadStep::Layer(layer.to_owned())),
            Some(_) => Err(format!("{id:?}: no layer has that name")),
            None => id.parse().map(PadStep::Action),
        }
    };
    match value {
        Value::Array(all) if all.len() > MOST_STEPS => {
            Err(format!("a button does at most {MOST_STEPS} things"))
        }
        Value::Array(all) => all.iter().map(one).collect(),
        one_of => Ok(vec![one(one_of)?]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn action(id: &str) -> PadStep {
        PadStep::Action(id.parse().unwrap())
    }

    #[test]
    fn a_button_is_looked_up_by_layer_then_app() {
        let (d, problems) = DeviceKeys::read(&json!({"name": "Pad", "pad": {
            "Base": {"global": {"183": "undo", "184": ["copy", "next-window", "paste"], "185": "switch-layer:Video"},
                     "app:photos": {"183": "photos.rotate"}},
            "Video": {"global": {"183": "media-play-pause"}},
        }}));
        assert_eq!(problems, [] as [String; 0]);
        let pad = d.pad.unwrap();
        let steps = |layer, app, code| pad.steps(layer, app, code).cloned();
        assert_eq!(steps("Base", None, 183), Some(vec![action("undo")]));
        assert_eq!(steps("Base", Some("photos"), 183), Some(vec![action("photos.rotate")]));
        assert_eq!(steps("Base", Some("mail"), 183), Some(vec![action("undo")]));
        assert_eq!(steps("Video", Some("photos"), 183), Some(vec![action("media-play-pause")]));
        let sequence = vec![action("copy"), action("next-window"), action("paste")];
        assert_eq!(steps("Video", None, 184), Some(sequence), "what a layer doesn't have is the base's");
        assert_eq!(steps("Base", None, 185), Some(vec![PadStep::Layer("Video".into())]));
        assert_eq!(steps("Base", None, 190), None);
        assert!(pad.has_layer("Video") && pad.has_layer(BASE_LAYER) && !pad.has_layer("Audio"));
    }

    #[test]
    fn what_a_device_cant_mean_is_left_out() {
        let (d, problems) = DeviceKeys::read(&json!({"profile": "PC-style", "pad": {
            "Base": {"global": {"1": "undo", "x": "undo", "2": "nope", "3": 4, "4": "switch-layer:"}, "text": {}},
            "": {},
        }}));
        assert_eq!(d.profile.as_deref(), Some("PC-style"));
        assert_eq!(d.pad.unwrap().0["Base"][&Context::Global].len(), 1);
        assert_eq!(problems.len(), 6, "{problems:?}");
        let keyboard = DeviceKeys::read(&json!({"name": "Keyboard"})).0;
        assert_eq!((keyboard.profile, keyboard.pad), (None, None));
    }
}
