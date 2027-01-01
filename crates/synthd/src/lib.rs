//! synthd: the `synth` service (see `protocol::synth`).
//!
//! It plays each [`Sound`] as Web Audio nodes in a web-audio-api-rs context
//! with no sound device ([`engine`]), and streams what they make to audiod
//! over a pipe ([`link`]), which audiod mixes over the rest at the volume.

pub mod engine;
pub mod graph;
pub mod library;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use bus_client::service::{bad_request, error, parse, to_value};
use bus_client::{Client, Incoming};
use library::Named;
use protocol::BusError;
use protocol::synth::{MAX_PLAYING, PlayParams, PlayResult, Playable, StopParams, code, method};
use serde_json::Value;

use engine::{Engine, Sink};

/// How often ended sounds are let go of (and an idle engine).
const TICK: Duration = Duration::from_millis(250);
/// How long to wait before asking audiod again, when it isn't there.
const RETRY: Duration = Duration::from_secs(1);

/// The service: the pipe to audiod, the rate audiod says, and the engine
/// while sounds play (started for the first, let go of when idle).
#[derive(Default)]
pub struct Synthd {
    engine: Option<Engine>,
    /// How many times [`Synthd::tick`] has run: none while nothing plays.
    ticks: u64,
    rate: Option<u32>,
    sink: Sink,
    /// The last sound's id. Kept here, not in the engine, so ids aren't used
    /// again when an idle engine is let go of and another started.
    next: u64,
}

impl Synthd {
    pub fn new() -> Synthd {
        Synthd::default()
    }

    /// Where the engine writes: audiod's pipe, set by [`link`].
    pub fn sink(&self) -> Sink {
        self.sink.clone()
    }

    /// Play at `rate` Hz from now on: an engine at another rate stops, with
    /// its sounds.
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = Some(rate);
        if self.engine.as_ref().is_some_and(|e| e.rate != rate) {
            self.engine = None;
        }
    }

    pub fn engine(&self) -> Option<&Engine> {
        self.engine.as_ref()
    }

    /// How many times [`Synthd::tick`] has run.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Answer `method` with `params`. A `play` by name finds only the starter
    /// sounds here: [`serve`] looks for saved ones first, on the bus.
    pub fn handle(&mut self, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::PLAY => {
                let p: PlayParams = parse(params)?;
                let named = match p.name {
                    Some(name) if p.sound.is_none() && p.melody.is_none() => library::starter(&name)
                        .ok_or_else(|| error(code::NOT_FOUND, format!("no sound is called {name:?}")))?,
                    Some(_) => return Err(bad_request("give one of sound, melody or name")),
                    None => {
                        Named { what: Playable::new(p.sound, p.melody).map_err(bad_request)?, alarm: false }
                    }
                };
                self.play(&named.what, p.alarm || named.alarm)
            }
            method::STOP => {
                let p: StopParams = parse(params)?;
                let stopped = self.engine.as_mut().is_some_and(|e| e.stop(&p.id));
                if stopped {
                    Ok(Value::Null)
                } else {
                    Err(error(code::NOT_FOUND, format!("no sound {:?} is playing", p.id)))
                }
            }
            other => Err(bad_request(format!("synth has no method {other:?}"))),
        }
    }

    /// Play `what` (checked), as an alarm or not, starting the engine if need be.
    pub fn play(&mut self, what: &Playable, alarm: bool) -> Result<Value, BusError> {
        let rate = self.rate.ok_or_else(|| error(code::NO_OUTPUT, "audiod isn't taking sound yet"))?;
        let sink = self.sink.clone();
        let engine = self.engine.get_or_insert_with(|| Engine::new(rate, sink));
        engine.tick();
        if engine.playing() >= MAX_PLAYING {
            return Err(error(code::TOO_MANY, format!("{MAX_PLAYING} sounds are already playing")));
        }
        self.next += 1;
        let id = self.next.to_string();
        engine.play(id.clone(), what, alarm);
        Ok(to_value(PlayResult { id, duration: what.duration() }))
    }

    /// Let go of ended sounds, and of the engine once it has been idle.
    pub fn tick(&mut self) {
        self.ticks += 1;
        if self.engine.as_mut().is_some_and(|e| e.tick()) {
            let e = self.engine.take().expect("checked");
            let (sent, dropped) = (e.stats.sent.load(Relaxed), e.stats.dropped.load(Relaxed));
            if dropped > 0 {
                log::warn!("synthd: idle; sent {sent} blocks, dropped {dropped} (audiod was behind)");
            } else {
                log::debug!("synthd: idle; sent {sent} blocks");
            }
        }
    }
}

/// Keep a `synth` stream open to audiod, opening another whenever it ends,
/// with the engine at the rate audiod says.
pub async fn link(bus: Client, synthd: Rc<RefCell<Synthd>>) {
    let mut told = false;
    loop {
        match open(&bus, &synthd).await {
            Ok(why) => {
                log::info!("synthd: audiod's stream ended ({why}); opening another");
                told = false;
            }
            Err(e) if !told => {
                log::info!("synthd: waiting for audiod: {e}");
                told = true;
            }
            Err(_) => {}
        }
        *synthd.borrow().sink.lock().unwrap() = None;
        tokio::time::sleep(RETRY).await;
    }
}

/// Open one `synth` stream and serve it until it ends: why it ended.
async fn open(bus: &Client, synthd: &Rc<RefCell<Synthd>>) -> Result<String, String> {
    use protocol::audio;
    let (read, write) = pipe().map_err(|e| format!("a pipe: {e}"))?;
    let mut stream = bus
        .request_stream_with(audio::SERVICE, audio::method::SYNTH, Value::Null, vec![read])
        .await
        .map_err(|e| format!("{e:?}"))?;
    let mut write = Some(write);
    loop {
        match stream.next().await {
            Some(Ok(v)) => {
                let opened: audio::SynthOpened = serde_json::from_value(v).map_err(|e| e.to_string())?;
                let mut s = synthd.borrow_mut();
                s.set_rate(opened.rate);
                if let Some(w) = write.take() {
                    *s.sink.lock().unwrap() = Some(w);
                }
                log::info!("synthd: playing through audiod at {} Hz", opened.rate);
            }
            Some(Err(e)) => return Ok(format!("{e:?}")),
            None => return Ok("closed".into()),
        }
    }
}

/// A pipe: its reading end for audiod, and its writing end. On Linux the pipe
/// is made small, so little sound waits in it.
fn pipe() -> std::io::Result<(std::os::fd::OwnedFd, std::fs::File)> {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    // SAFETY: two ints for pipe(2) to fill.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe(2) just made both, and nothing else owns them.
    let (read, write) =
        unsafe { (std::os::fd::OwnedFd::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // 16 KiB: about 40 ms of stereo f32 at 48 kHz. Best effort.
        // SAFETY: fcntl on a descriptor this function owns.
        unsafe { libc::fcntl(write.as_raw_fd(), libc::F_SETPIPE_SZ, 16_384) };
    }
    Ok((read, write))
}

/// The name a `play` asks for, if it asks by name alone, and whether as an alarm.
fn by_name(method: &str, params: &Value) -> Option<(String, bool)> {
    if method != method::PLAY {
        return None;
    }
    let p: PlayParams = serde_json::from_value(params.clone()).ok()?;
    p.name.filter(|_| p.sound.is_none() && p.melody.is_none()).map(|n| (n, p.alarm))
}

/// Serve on `bus`, which must already have claimed `synth`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
/// `synthd` is shared so a test can look at it while it serves.
pub async fn serve(bus: Client, synthd: Rc<RefCell<Synthd>>) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    tokio::task::spawn_local(link(bus.clone(), synthd.clone()));
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // A sound looked up by name starts off this loop, which may be waiting
    // with its tick off: this wakes it to look again.
    let started = Rc::new(tokio::sync::Notify::new());
    loop {
        // With no engine there is nothing to let go of, so no tick: an idle
        // synthd sleeps until a request comes (#1806).
        let live = synthd.borrow().engine.is_some();
        tokio::select! {
            incoming = requests.next() => match incoming {
                Some(Incoming::Request { id, method, params, .. }) => match by_name(&method, &params) {
                    // Looking a name up waits on db: off the request loop.
                    Some((name, alarm)) => {
                        let (bus, synthd, started) = (bus.clone(), synthd.clone(), started.clone());
                        tokio::task::spawn_local(async move {
                            let found = library::find(&bus, &name).await;
                            let answer = found.and_then(|n| synthd.borrow_mut().play(&n.what, alarm || n.alarm));
                            started.notify_one();
                            let _ = bus.respond(id, answer).await;
                        });
                    }
                    None => {
                        let answer = synthd.borrow_mut().handle(&method, params);
                        let _ = bus.respond(id, answer).await;
                    }
                },
                Some(Incoming::Cancel { .. }) => {}
                None => break,
            },
            _ = started.notified() => {}
            _ = tick.tick(), if live => synthd.borrow_mut().tick(),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
