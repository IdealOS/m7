//! Speaking the selected text aloud: the Edit commands' Speak Selection, which
//! is Stop Speaking while something's being said. speechd makes the speech (see
//! `protocol::speech`). It takes [`MAX_TEXT`] bytes at a time, so longer text
//! goes to it in parts, each once the one before has been heard.

use protocol::speech::{self, MAX_TEXT, SpeakParams};
use protocol::surface::EditAction;

use super::actions::By;
use super::*;

/// The voice it's said in: the one built into speechd, so always there.
const VOICE: &str = "heart";

/// How long a web page has to answer with its selection. With nothing selected it
/// never does, and what the page copies later is for the clipboard.
const PAGE_ANSWERS: Duration = Duration::from_secs(1);

/// What's being said.
pub(super) struct Speaking {
    /// The request speaking the part under way.
    token: u64,
    /// What's left to say after it.
    rest: String,
}

/// A web page asked for its selection, to say it.
pub(super) struct AskedPage {
    node: NodeId,
    until: Instant,
}

/// The first part of `text` to say, at most `most` bytes, and the rest: cut after
/// the last sentence or line that fits, else between words, else between characters.
fn next_part(text: &str, most: usize) -> (&str, &str) {
    let text = text.trim();
    if text.len() <= most {
        return (text, "");
    }
    let head = &text[..text.floor_char_boundary(most)];
    let sentence = head
        .char_indices()
        .rev()
        .find(|&(i, c)| {
            let next = text[i + c.len_utf8()..].chars().next();
            c == '\n' || matches!(c, '.' | '!' | '?') && next.is_some_and(char::is_whitespace)
        })
        .map(|(i, c)| i + c.len_utf8());
    let cut = sentence.or_else(|| head.rfind(char::is_whitespace)).unwrap_or(head.len());
    (text[..cut].trim_end(), text[cut..].trim_start())
}

impl Desktop {
    /// Say what's selected where the focus is, or stop what's being said. None if
    /// there's nothing to say or stop here.
    pub(super) fn speak_or_stop(&mut self) -> Option<By> {
        if self.speaking.take().is_some() {
            self.request(None, speech::SERVICE, speech::method::STOP, Value::Null);
            return Some(By::System);
        }
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        if let Some(node) = focus.filter(|&n| self.web_surface(n)) {
            // The page's selection is its own: it tells it as a copy.
            self.surface_edit(node, EditAction::Copy);
            self.asked_page = Some(AskedPage { node, until: Instant::now() + PAGE_ANSWERS });
            return Some(By::Widget);
        }
        if let Some(text) = focus.and_then(|n| self.selected_text(n)) {
            self.say(text);
            return Some(By::System);
        }
        self.app_action(&protocol::keymap::Standard::Speak.into())
    }

    /// Whether [`Desktop::speak_or_stop`] would do something now.
    pub(super) fn can_speak_or_stop(&self) -> bool {
        let focus = self.focus.filter(|&n| self.scene.node(n).is_some());
        self.speaking.is_some()
            || focus.is_some_and(|n| self.web_surface(n) || self.selected_text(n).is_some())
            || self.declared(&protocol::keymap::Standard::Speak.into()).is_some_and(|(_, a)| a.enabled)
    }

    /// The text selected in `node`, if there's any to say. Never a secret field's.
    fn selected_text(&self, node: NodeId) -> Option<String> {
        let text = match self.kind(node)? {
            NodeKind::TextField | NodeKind::TextArea => {
                if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) {
                    return None;
                }
                self.edits.get(&node)?.selected_text()
            }
            NodeKind::Terminal => self.terms.get(&node)?.selected_text(),
            _ => self.read_selected_text(node)?,
        };
        (!text.trim().is_empty()).then_some(text)
    }

    /// Say `text`, instead of anything being said.
    fn say(&mut self, text: String) {
        self.speaking = None;
        let (part, rest) = next_part(&text, MAX_TEXT);
        if part.is_empty() {
            return;
        }
        let params = SpeakParams { voice: VOICE.into(), text: part.to_owned(), stream: true };
        let token = self.next_token;
        self.next_token += 1;
        self.pending.insert(token, Pending::Speech);
        self.speaking = Some(Speaking { token, rest: rest.to_owned() });
        let params = serde_json::to_value(params).expect("serializes");
        self.outbox.push(Out::Speak { token, params });
    }

    /// speechd's answer to the part that request `token` said: it has been heard,
    /// so the next is said, or it was stopped or failed, which ends it.
    pub(super) fn spoken(&mut self, token: u64, result: Result<Value, BusError>) {
        // Stopped here, or something else is being said since.
        let Some(speaking) = self.speaking.take_if(|s| s.token == token) else { return };
        match result {
            Ok(_) => self.say(speaking.rest),
            // By Voice Lab, say, speaking instead.
            Err(e) if e.code == speech::code::STOPPED => {}
            Err(e) => log::warn!("couldn't speak the selection: {}: {}", e.code, e.message),
        }
    }

    /// Text that web page `node` copied: said, if it was asked for its selection to
    /// say. Whether it was; if not it's for the clipboard.
    pub(super) fn say_copied(&mut self, node: NodeId, text: &str) -> bool {
        let asked = self.asked_page.take_if(|a| a.node == node);
        if asked.is_none_or(|a| Instant::now() > a.until) {
            return false;
        }
        self.say(text.to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::next_part;

    #[test]
    fn text_is_cut_after_a_sentence_else_a_word_else_a_character() {
        assert_eq!(next_part("  Short.  ", 20), ("Short.", ""));
        assert_eq!(next_part("One. Two is 3.5 long. Three", 23), ("One. Two is 3.5 long.", "Three"));
        assert_eq!(next_part("One. Two is 3.5 long", 16), ("One.", "Two is 3.5 long"), "not in a number");
        assert_eq!(next_part("a title\nand more words", 15), ("a title", "and more words"));
        assert_eq!(next_part("no stop in here", 9), ("no stop", "in here"));
        assert_eq!(next_part("ééé", 3), ("é", "éé"));
        assert_eq!(next_part(" \n ", 9), ("", ""));
    }

    #[test]
    fn all_of_a_long_text_is_said() {
        let text = "Some words, then more. ".repeat(50);
        let (mut rest, mut said) = (text.as_str(), Vec::new());
        while !rest.is_empty() {
            let (part, after) = next_part(rest, 100);
            assert!(!part.is_empty() && part.len() <= 100);
            said.push(part);
            rest = after;
        }
        assert_eq!(said.join(" "), text.trim());
    }
}
