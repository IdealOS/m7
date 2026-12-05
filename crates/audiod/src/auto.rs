//! Playing to a Bluetooth headset as it connects, and going back as it leaves.
//!
//! audiod looks at the connected headsets every few seconds and hands the list
//! to [`AutoSwitch::update`], which says what to do. A headset switched to this
//! way is a passing override: the `audio.output` setting stays as the user set
//! it, and is what audiod goes back to. Choosing an output ends the override
//! ([`AutoSwitch::clear`]).

/// What to do after looking at the headsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Nothing.
    None,
    /// Play to this headset, which has just connected.
    SwitchTo(String),
    /// The headset switched to has gone: pause, and go back to the output chosen.
    Left(String),
}

#[derive(Debug, Default)]
pub struct AutoSwitch {
    /// The headsets connected when last looked, or `None` before the first look.
    known: Option<Vec<String>>,
    /// The headset switched to, while it's the one playing.
    using: Option<String>,
}

impl AutoSwitch {
    /// The headset switched to, which comes before the output chosen.
    pub fn using(&self) -> Option<&str> {
        self.using.as_deref()
    }

    /// The user chose an output: that's the one to play to now.
    pub fn clear(&mut self) {
        self.using = None;
    }

    /// The headsets connected now (output ids), and whether to switch to new
    /// ones (the `audio.auto_switch` setting). Headsets there at the first
    /// look aren't new: audiod starting isn't a headset connecting. Of two that
    /// connect at once, the first is played to.
    pub fn update(&mut self, connected: &[String], enabled: bool) -> Change {
        let known = self.known.replace(connected.to_vec());
        if let Some(h) = &self.using
            && !connected.contains(h)
        {
            return Change::Left(self.using.take().expect("checked above"));
        }
        let Some(known) = known else { return Change::None };
        match connected.iter().find(|h| !known.contains(h)) {
            Some(h) if enabled && self.using.as_ref() != Some(h) => {
                self.using = Some(h.clone());
                Change::SwitchTo(h.clone())
            }
            _ => Change::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_headset_connecting_is_switched_to_and_leaving_goes_back() {
        let mut auto = AutoSwitch::default();
        assert_eq!(auto.update(&[], true), Change::None);
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), true), Change::SwitchTo("bluetooth_A".into()));
        assert_eq!(auto.using(), Some("bluetooth_A"));
        // Still there: nothing more to do.
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), true), Change::None);
        assert_eq!(auto.update(&[], true), Change::Left("bluetooth_A".into()));
        assert_eq!(auto.using(), None);
        assert_eq!(auto.update(&[], true), Change::None);
        // Back again (AirPods out of their case): switched to again.
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), true), Change::SwitchTo("bluetooth_A".into()));
    }

    #[test]
    fn headsets_there_at_the_start_arent_switched_to() {
        let mut auto = AutoSwitch::default();
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), true), Change::None);
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), true), Change::None);
        // Nor does its leaving mean anything: it wasn't switched to.
        assert_eq!(auto.update(&[], true), Change::None);
    }

    #[test]
    fn switched_off_it_leaves_the_output_alone() {
        let mut auto = AutoSwitch::default();
        auto.update(&[], false);
        assert_eq!(auto.update(&ids(&["bluetooth_A"]), false), Change::None);
        assert_eq!(auto.update(&[], false), Change::None);
    }

    #[test]
    fn switched_off_while_using_one_it_still_goes_back_when_it_leaves() {
        let mut auto = AutoSwitch::default();
        auto.update(&[], true);
        auto.update(&ids(&["bluetooth_A"]), true);
        assert_eq!(auto.update(&[], false), Change::Left("bluetooth_A".into()));
    }

    #[test]
    fn a_choice_ends_the_switch() {
        let mut auto = AutoSwitch::default();
        auto.update(&[], true);
        auto.update(&ids(&["bluetooth_A"]), true);
        auto.clear();
        assert_eq!(auto.using(), None);
        // Its leaving is then the chosen output's business, not this.
        assert_eq!(auto.update(&[], true), Change::None);
    }

    #[test]
    fn a_second_headset_connecting_is_switched_to() {
        let mut auto = AutoSwitch::default();
        auto.update(&[], true);
        auto.update(&ids(&["bluetooth_A"]), true);
        assert_eq!(
            auto.update(&ids(&["bluetooth_A", "bluetooth_B"]), true),
            Change::SwitchTo("bluetooth_B".into())
        );
        // The first leaving doesn't matter now.
        assert_eq!(auto.update(&ids(&["bluetooth_B"]), true), Change::None);
        assert_eq!(auto.update(&[], true), Change::Left("bluetooth_B".into()));
    }
}
