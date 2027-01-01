//! `inspect_input`'s events as the inputs a backend would have sent for them:
//! a click is a move then a press and a release, held modifiers are reported
//! before what they change and let go after, a key is pressed and let go, and
//! typed text is a key a character.

use protocol::keymap::Action;
use protocol::scene::{InputButton, InputEvent, InputMods};

use crate::input::{Input, Key, Mods};

/// What an event comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Input(Input),
    /// An action, in window `window` if it names one.
    Action {
        action: Action,
        window: Option<u64>,
    },
    /// A button of the macro pad with this id.
    PadButton {
        device: String,
        button: u32,
    },
}

/// What `events` stand for, in order, or why one can't be read.
pub fn steps(events: &[InputEvent]) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for e in events {
        match e {
            InputEvent::Action { action, window } => {
                steps.push(Step::Action { action: action.parse()?, window: *window })
            }
            InputEvent::PadButton { device, button } => {
                steps.push(Step::PadButton { device: device.clone(), button: *button })
            }
            e => steps.extend(inputs(std::slice::from_ref(e))?.into_iter().map(Step::Input)),
        }
    }
    Ok(steps)
}

/// The inputs `events` stand for: none for an action or a pad's button, which aren't.
fn inputs(events: &[InputEvent]) -> Result<Vec<Input>, String> {
    let mut out = Vec::new();
    for e in events {
        match e {
            InputEvent::Action { .. } | InputEvent::PadButton { .. } => {}
            InputEvent::Move { x, y } => out.push(Input::MotionTo { x: *x, y: *y }),
            InputEvent::Down { button } => out.push(press(*button, true)),
            InputEvent::Up { button } => out.push(press(*button, false)),
            InputEvent::Click { x, y, button, count, mods } => {
                out.push(Input::MotionTo { x: *x, y: *y });
                held(&mut out, *mods, |out| {
                    for _ in 0..count.unwrap_or(1).clamp(1, 3) {
                        out.push(press(*button, true));
                        out.push(press(*button, false));
                    }
                });
            }
            InputEvent::Key { key, mods } => {
                let key = named(key)?;
                let m = mods_of(*mods);
                held(&mut out, *mods, |out| out.extend([Input::Key { key, mods: m }, Input::KeyUp { key }]));
            }
            InputEvent::Text { text } => {
                out.extend(
                    text.chars()
                        .map(Key::Char)
                        .flat_map(|key| [Input::Key { key, mods: Mods::default() }, Input::KeyUp { key }]),
                );
            }
            InputEvent::Scroll { x, y, dx, dy } => {
                match (x, y) {
                    (Some(x), Some(y)) => out.push(Input::MotionTo { x: *x, y: *y }),
                    (None, None) => {}
                    _ => return Err("scroll takes both x and y, or neither".into()),
                }
                out.push(Input::Scroll { dx: *dx, dy: *dy });
            }
        }
    }
    Ok(out)
}

pub(crate) fn press(button: InputButton, pressed: bool) -> Input {
    match button {
        InputButton::Primary => Input::Button { pressed },
        InputButton::Secondary => Input::Secondary { pressed },
    }
}

pub(crate) fn mods_of(m: Option<InputMods>) -> Mods {
    let m = m.unwrap_or_default();
    Mods { ctrl: m.ctrl, alt: m.alt, shift: m.shift, logo: m.logo }
}

/// `body`'s inputs with `mods` held around them, as a keyboard reports them.
fn held(out: &mut Vec<Input>, mods: Option<InputMods>, body: impl FnOnce(&mut Vec<Input>)) {
    let m = mods_of(mods);
    let any = m != Mods::default();
    if any {
        out.push(Input::Modifiers(m));
    }
    body(out);
    if any {
        out.push(Input::Modifiers(Mods::default()));
    }
}

/// A key by name (`enter`, `left`), or a single character.
pub(crate) fn named(name: &str) -> Result<Key, String> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Ok(Key::Char(c));
    }
    Ok(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "printscreen" => Key::PrintScreen,
        "space" => Key::Char(' '),
        _ => return Err(format!("no key is called {name:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_moves_then_presses_and_lets_go() {
        let got = inputs(&[InputEvent::Click {
            x: 5.0,
            y: 6.0,
            button: InputButton::Primary,
            count: Some(2),
            mods: None,
        }])
        .unwrap();
        let (down, up) = (Input::Button { pressed: true }, Input::Button { pressed: false });
        assert_eq!(got, vec![Input::MotionTo { x: 5.0, y: 6.0 }, down, up, down, up]);
    }

    #[test]
    fn modifiers_are_held_around_what_they_change() {
        let cmd = InputMods { logo: true, ..Default::default() };
        let got = inputs(&[InputEvent::Key { key: "a".into(), mods: Some(cmd) }]).unwrap();
        let m = Mods { logo: true, ..Default::default() };
        assert_eq!(
            got,
            vec![
                Input::Modifiers(m),
                Input::Key { key: Key::Char('a'), mods: m },
                Input::KeyUp { key: Key::Char('a') },
                Input::Modifiers(Mods::default())
            ]
        );
    }

    #[test]
    fn text_is_a_key_a_character_and_keys_go_by_name() {
        let got = inputs(&[InputEvent::Text { text: "Hi!".into() }]).unwrap();
        let keys: Vec<_> = got
            .iter()
            .filter_map(|i| match i {
                Input::Key { key: Key::Char(c), .. } => Some(*c),
                Input::KeyUp { .. } => None,
                _ => Some('?'),
            })
            .collect();
        assert_eq!(keys, vec!['H', 'i', '!']);
        assert_eq!(named("Enter"), Ok(Key::Enter));
        assert_eq!(named("space"), Ok(Key::Char(' ')));
        assert!(named("hyper").is_err());
    }

    #[test]
    fn a_scroll_needs_a_whole_point_or_none() {
        let at = inputs(&[InputEvent::Scroll { x: Some(1.0), y: Some(2.0), dx: 0.0, dy: 3.0 }]).unwrap();
        assert_eq!(at, vec![Input::MotionTo { x: 1.0, y: 2.0 }, Input::Scroll { dx: 0.0, dy: 3.0 }]);
        assert!(inputs(&[InputEvent::Scroll { x: Some(1.0), y: None, dx: 0.0, dy: 3.0 }]).is_err());
    }
}
