//! The microphone sign: while anything records from the microphone, the top bar says so,
//! and which app it is, so that none listens unseen. audiod says who, in the status the
//! media control follows too; the app's name is its installed document's, never what the
//! app says of itself.

use super::*;

#[derive(Debug, Default)]
pub(super) struct Listening {
    /// Who is recording, as audiod says: an app's id, a service's name, or `tool`.
    who: Option<String>,
    /// That app's name, once db has said.
    name: Option<String>,
}

impl Desktop {
    /// audiod's status changed: show who is recording, if anyone.
    pub(super) fn follow_listener(&mut self) {
        let who = self.audio.as_ref().and_then(|a| a.recording.clone());
        if who == self.listening.who {
            return;
        }
        self.listening = Listening { who: who.clone(), name: None };
        self.show_listening();
        match who {
            // Only an app's id has dots: services and tools have no document to ask for.
            Some(app) if app.contains('.') => {
                let params = json!({"type": "App", "where": {"id": app.clone()}, "limit": 1});
                self.request(Some(Pending::Listener { app }), "db", "query", params);
            }
            Some(_) => self.say_listening(),
            None => {}
        }
    }

    /// db said what `app` is called, or couldn't.
    pub(super) fn listener_named(&mut self, app: &str, result: Result<Value, BusError>) {
        if self.listening.who.as_deref() != Some(app) {
            return; // It has stopped, or another has started.
        }
        self.listening.name = result.ok().and_then(|found| {
            Some(found.get("docs")?.get(0)?.get("data")?.get("name")?.as_str()?.to_owned())
        });
        self.show_listening();
        self.say_listening();
    }

    /// Put the sign in the top bar, or take it away.
    pub(super) fn show_listening(&mut self) {
        let label =
            self.listening.who.is_some().then(|| self.listening.name.as_deref().unwrap_or("Microphone on"));
        shell::set_listening(&mut self.scene, self.seat.bounds().0, label);
        self.show_minimized();
    }

    /// A full-screen window covers the top bar: say it over the window instead.
    fn say_listening(&mut self) {
        if !self.is_full_screen() {
            return;
        }
        let note = match &self.listening.name {
            Some(name) => format!("{name} is using the microphone"),
            None => "The microphone is on".to_owned(),
        };
        self.show_note(&note);
    }
}
