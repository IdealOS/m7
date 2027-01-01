//! The compositor on the bus.
//!
//! The frame loop must never wait on I/O, so the bus lives on its own thread with
//! a small tokio runtime. It claims `compositor`, passes each request and cancel to
//! the frame loop as a [`Call`] (then calls the backend's `wake`, so a sleeping loop
//! notices), and sends back the [`Out`]s the loop produces. The compositor's own
//! requests (loading bound fields, listing and launching apps) go out the same
//! way, and their answers come back as [`Call::Reply`].
//!
//! Without a bus (hosted development with no `busd` running) the compositor still
//! runs; it just has no app windows.

use std::ops::ControlFlow;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use bus_client::{Client, Incoming};
use protocol::keymap::{Bindings, Profile};
use protocol::scene::SERVICE;

use crate::desktop::{Call, Out};
use crate::turns::{Refused, Turns};

/// The most one part of the selected text takes to say: 2,000 bytes are about two
/// minutes, and the voice may have to be loaded first.
const SPEECH_ENDS: Duration = Duration::from_secs(600);

/// The error code of a request refused because its sender has too many waiting.
pub const BUSY: &str = "busy";

/// Why a request failed, as the bus says it.
fn bus_error(e: bus_client::CallError) -> protocol::BusError {
    match e {
        bus_client::CallError::Bus(b) => b,
        other => protocol::BusError { code: other.code().into(), message: other.to_string() },
    }
}

/// How long the frame loop handles requests before it goes back to input and
/// drawing: a quarter of a 60 Hz frame. An app that sends requests as fast as they're
/// handled would otherwise keep the loop in them for as long as it does (#1430: the
/// pointer was 18 to 66 s late on the Pi 4).
pub const CALL_BUDGET: Duration = Duration::from_millis(4);

/// The frame loop's end of the bridge.
pub struct Bridge {
    calls: mpsc::Receiver<Call>,
    out: tokio::sync::mpsc::UnboundedSender<Out>,
    /// Wakes the frame loop, as the bus thread does after queueing a request.
    wake: Arc<dyn Fn() + Send + Sync>,
    /// What has arrived, in the order it's handled (see [`crate::turns`]).
    turns: std::cell::RefCell<Turns>,
}

impl Bridge {
    /// Hand the requests waiting for the frame loop to `handle` in turn, for at most
    /// `budget`: always one if there is one, then more until the time is up. If
    /// some are left then, it wakes the loop again, so they're handled after the loop
    /// has had its turn at input and drawing. Returns whether some were left.
    pub fn drain(&self, budget: Duration, mut handle: impl FnMut(Call)) -> bool {
        let started = std::time::Instant::now();
        loop {
            self.take_arrivals();
            // Not borrowed while `handle` runs.
            let next = self.turns.borrow_mut().pop();
            let Some(call) = next else { return false };
            handle(call);
            if started.elapsed() >= budget {
                self.take_arrivals();
                let more = !self.turns.borrow().is_empty();
                if more {
                    (self.wake)();
                }
                return more;
            }
        }
    }

    /// Everything waiting now, in the order it's handled, with no limit on time: for
    /// the tests and tools that poll, which draw nothing in between.
    pub fn calls(&self) -> std::vec::IntoIter<Call> {
        self.take_arrivals();
        let mut turns = self.turns.borrow_mut();
        std::iter::from_fn(|| turns.pop()).collect::<Vec<_>>().into_iter()
    }

    /// Move what the bus thread queued into the line, refusing the requests of a
    /// sender that has too many waiting.
    fn take_arrivals(&self) {
        let mut turns = self.turns.borrow_mut();
        for call in self.calls.try_iter() {
            let Err(Refused { call, nth }) = turns.push(call) else { continue };
            let (Call::Request { id, from, .. }
            | Call::Screenshot { id, from, .. }
            | Call::DrawSurface { id, from, .. }) = call
            else {
                continue; // only requests are refused
            };
            if nth == 1 {
                log::warn!(
                    "bus: {from:?} has {} requests waiting; refusing more until they're handled",
                    crate::turns::AHEAD + crate::turns::WAITING
                );
            }
            let error =
                protocol::BusError { code: BUSY.into(), message: "too many requests are waiting".into() };
            let _ = self.out.send(Out::Respond { id, result: Err(error) });
        }
    }

    /// Send answers and window events back to apps.
    pub fn send(&self, outs: impl IntoIterator<Item = Out>) {
        for out in outs {
            let _ = self.out.send(out);
        }
    }
}

/// Connect to the bus (the connection session handed over, or the default socket)
/// and claim `compositor`. `wake` is called after each request is queued. Returns
/// `None`, after logging why, if there's no bus.
pub fn connect(wake: impl Fn() + Send + Sync + 'static) -> Option<Bridge> {
    connect_with(None, wake)
}

/// Like [`connect`], to the broker at `socket` if given (for tests).
pub fn connect_with(
    socket: Option<std::path::PathBuf>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Option<Bridge> {
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
    let wake_again = wake.clone();
    let (calls_tx, calls) = mpsc::channel();
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (ready_tx, ready) = mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("bus".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(r) => r,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            };
            runtime.block_on(async move {
                let bus = match connect_and_claim(socket).await {
                    Ok(bus) => bus,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                let Some(mut requests) = bus.take_requests() else { return };
                tokio::spawn(follow_grants(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_theme(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_style_sheets(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_keymaps(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_app_keymaps(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(ask_saved_windows(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_audio(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_backups(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_battery(bus.clone(), calls_tx.clone(), wake.clone()));
                tokio::spawn(follow_disk(calls_tx.clone(), wake.clone()));
                let sender = bus.clone();
                let replies = calls_tx.clone();
                let woken = wake.clone();
                // Held while a screenshot is written.
                let writing = Arc::new(tokio::sync::Mutex::new(()));
                // Terminal attachments in flight, by node.
                let mut attached: std::collections::HashMap<protocol::NodeId, tokio::task::JoinHandle<()>> =
                    std::collections::HashMap::new();
                // When the frame loop drops its `Bridge`, the outgoing queue closes; that
                // ends this thread, which closes the connection and frees the name.
                let (gone_tx, mut gone) = tokio::sync::oneshot::channel::<()>();
                tokio::spawn(async move {
                    let _gone = gone_tx;
                    while let Some(out) = out_rx.recv().await {
                        let sent = match out {
                            Out::Part { id, data } => sender.stream(id, data).await,
                            Out::Respond { id, result } => sender.respond(id, result).await,
                            Out::FetchBlob { hash, app } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    let result = fetch_blob(&bus, &hash, app.as_deref()).await;
                                    if replies.send(Call::Blob { hash, app, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                            Out::FetchTree { service, id, app } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    let result = fetch_tree(&bus, &service, &id, app.as_deref()).await;
                                    if replies.send(Call::Tree { service, id, app, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                            Out::Export { id, job } => {
                                let bus = sender.clone();
                                tokio::spawn(async move {
                                    let result = export(&bus, job).await;
                                    if let Err(e) = bus.respond(id, result).await {
                                        log::warn!("bus: couldn't answer an export: {e}");
                                    }
                                });
                                Ok(())
                            }
                            Out::Screenshot { id, job } => {
                                let (bus, writing) = (sender.clone(), writing.clone());
                                tokio::spawn(async move {
                                    // One at a time, in the order they were taken.
                                    let _turn = writing.lock().await;
                                    let result = tokio::task::spawn_blocking(move || job.run())
                                        .await
                                        .unwrap_or_else(|e| {
                                            Err(protocol::bus::BusError {
                                                code: "unavailable".into(),
                                                message: format!("writing the PNG failed: {e}"),
                                            })
                                        });
                                    if let Err(e) = bus.respond(id, result).await {
                                        log::warn!("bus: couldn't answer a screenshot: {e}");
                                    }
                                });
                                Ok(())
                            }
                            Out::KeepShot { token, job } => {
                                let (bus, writing) = (sender.clone(), writing.clone());
                                let (replies, woken) = (replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    let result = {
                                        let _turn = writing.lock().await;
                                        keep_shot(&bus, job).await
                                    };
                                    if replies.send(Call::Reply { token, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                            Out::KeepFilm { token, job } => {
                                let bus = sender.clone();
                                let (replies, woken) = (replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    let result = keep_film(&bus, *job).await;
                                    if replies.send(Call::Reply { token, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                            Out::TapSound { pipe } => {
                                let bus = sender.clone();
                                tokio::spawn(async move {
                                    use protocol::audio::{SERVICE, method::TAP};
                                    let (params, fds) = (serde_json::Value::Null, vec![pipe.0.into()]);
                                    let mut parts =
                                        match bus.request_stream_with(SERVICE, TAP, params, fds).await {
                                            Ok(parts) => parts,
                                            Err(e) => return log::warn!("recording: without sound: {e}"),
                                        };
                                    // It ends when the recorder closes its end of the pipe.
                                    while let Some(part) = parts.next().await {
                                        if let Err(e) = part {
                                            log::warn!("recording: no more sound: {e}");
                                        }
                                    }
                                });
                                Ok(())
                            }
                            Out::ReadSource { id, app, file } => {
                                let bus = sender.clone();
                                tokio::spawn(async move {
                                    let result = crate::source::read(&bus, &app, file.as_deref()).await;
                                    if let Err(e) =
                                        bus.respond(id, result.map(|r| serde_json::json!(r))).await
                                    {
                                        log::warn!("bus: couldn't answer with an app's source: {e}");
                                    }
                                });
                                Ok(())
                            }
                            Out::Attach { node, params } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                let task = tokio::spawn(async move {
                                    match bus
                                        .request_stream(
                                            protocol::pty::SERVICE,
                                            protocol::pty::method::ATTACH,
                                            params,
                                        )
                                        .await
                                    {
                                        Ok(mut frames) => {
                                            while let Some(Ok(frame)) = frames.next().await {
                                                if replies.send(Call::Screen { node, frame }).is_err() {
                                                    return;
                                                }
                                                woken();
                                            }
                                        }
                                        Err(e) => log::warn!("bus: couldn't attach a terminal: {e}"),
                                    }
                                    if replies.send(Call::ScreenEnd { node }).is_ok() {
                                        woken();
                                    }
                                });
                                if let Some(old) = attached.insert(node, task) {
                                    old.abort();
                                }
                                attached.retain(|_, t| !t.is_finished());
                                Ok(())
                            }
                            Out::AttachSurface { node, service, params } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                let task = tokio::spawn(async move {
                                    match bus
                                        .request_stream(&service, protocol::surface::method::ATTACH, params)
                                        .await
                                    {
                                        Ok(mut parts) => {
                                            while let Some(Ok((part, fds))) = parts.next_with_fds().await {
                                                if replies
                                                    .send(Call::SurfacePart { node, part, fds })
                                                    .is_err()
                                                {
                                                    return;
                                                }
                                                woken();
                                            }
                                        }
                                        Err(e) => {
                                            log::warn!("bus: couldn't attach a surface to {service}: {e}")
                                        }
                                    }
                                    if replies.send(Call::SurfaceEnd { node }).is_ok() {
                                        woken();
                                    }
                                });
                                if let Some(old) = attached.insert(node, task) {
                                    old.abort();
                                }
                                attached.retain(|_, t| !t.is_finished());
                                Ok(())
                            }
                            Out::Follow { node, params } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                let task = tokio::spawn(async move {
                                    match bus.request_stream(protocol::db::SERVICE, "watch", params).await {
                                        Ok(mut parts) => {
                                            while let Some(Ok(event)) = parts.next().await {
                                                if replies.send(Call::Doc { node, event }).is_err() {
                                                    return;
                                                }
                                                woken();
                                            }
                                        }
                                        Err(e) => {
                                            log::warn!("bus: couldn't follow a bound field's document: {e}")
                                        }
                                    }
                                });
                                if let Some(old) = attached.insert(node, task) {
                                    old.abort();
                                }
                                attached.retain(|_, t| !t.is_finished());
                                Ok(())
                            }
                            Out::Detach { node } => {
                                // Dropping the stream (aborting its task) tells ptyd.
                                if let Some(task) = attached.remove(&node) {
                                    task.abort();
                                }
                                Ok(())
                            }
                            Out::Speak { token, params } => {
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    use protocol::speech::{SERVICE, method::SPEAK};
                                    let result =
                                        bus.request_timeout(SERVICE, SPEAK, params, SPEECH_ENDS).await;
                                    let result = result.map_err(bus_error);
                                    if replies.send(Call::Reply { token, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                            Out::Request { token, to, method, params } => {
                                // Answered in its own task, so a slow service doesn't
                                // hold up answers to apps.
                                let (bus, replies, woken) = (sender.clone(), replies.clone(), woken.clone());
                                tokio::spawn(async move {
                                    let result = bus.request(&to, &method, params).await.map_err(bus_error);
                                    if replies.send(Call::Reply { token, result }).is_ok() {
                                        woken();
                                    }
                                });
                                Ok(())
                            }
                        };
                        if let Err(e) = sent {
                            log::warn!("bus: couldn't answer an app: {e}");
                        }
                    }
                });
                loop {
                    let incoming = tokio::select! {
                        incoming = requests.next() => incoming,
                        _ = &mut gone => return,
                    };
                    let Some(incoming) = incoming else { break };
                    let call = match incoming {
                        Incoming::Request { id, from, method, params, fds, .. }
                            if method == protocol::scene::method::SCREENSHOT =>
                        {
                            Call::Screenshot { id, from, params, fd: fds.into_iter().next() }
                        }
                        Incoming::Request { id, from, method, params, fds, .. }
                            if method == protocol::scene::method::DRAW_SURFACE =>
                        {
                            Call::DrawSurface { id, from, params, fds }
                        }
                        Incoming::Request { id, from, method, params, stream, .. } => {
                            Call::Request { id, from, method, params, stream }
                        }
                        Incoming::Cancel { id } => Call::Cancel { id },
                    };
                    if calls_tx.send(call).is_err() {
                        break; // the frame loop has gone
                    }
                    wake();
                }
                log::warn!("bus: the connection closed; app windows will stop updating");
            });
        })
        .ok()?;
    match ready.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => {
            log::info!("bus: serving {SERVICE}");
            Some(Bridge { calls, out, wake: wake_again, turns: Default::default() })
        }
        Ok(Err(e)) => {
            log::warn!("bus: {e}; running without app windows");
            None
        }
        Err(_) => {
            log::warn!("bus: no answer from the broker; running without app windows");
            None
        }
    }
}

/// Ask session for the windows that were open before a restart, for the frame loop
/// to put back as their apps open them. Asking also tells session the compositor is
/// up, so it starts those apps. Without an answer (no session, or an older one)
/// nothing comes back, and the frame loop reports no windows.
async fn ask_saved_windows(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::session::{SERVICE as SESSION, WindowLayout, method};
    let layout = match bus.request(SESSION, method::SAVED_WINDOWS, serde_json::Value::Null).await {
        Ok(v) => serde_json::from_value::<WindowLayout>(v).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    match layout {
        Ok(layout) => {
            if calls.send(Call::SavedWindows { layout }).is_ok() {
                wake();
            }
        }
        Err(e) => log::info!("bus: session isn't keeping windows across restarts: {e}"),
    }
}

/// Pass permd's grant tables to the frame loop: the current one, then each change.
/// (The desktop keeps the newest, by version.)
async fn follow_grants(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::perm::{self, GrantsResult};
    let mut sub = match bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("bus: cannot follow grants: {e}; apps get no capabilities");
            return;
        }
    };
    let pass = |table: GrantsResult| {
        let sent = calls.send(Call::Grants(table)).is_ok();
        if sent {
            wake();
        }
        sent
    };
    if let Ok(v) = bus.request(perm::SERVICE, perm::method::GRANTS, serde_json::json!({})).await
        && let Ok(table) = serde_json::from_value(v)
        && !pass(table)
    {
        return;
    }
    while let Some(p) = sub.next().await {
        if p.from != Some(protocol::Sender::Service(perm::SERVICE.into())) {
            continue;
        }
        if let Ok(table) = serde_json::from_value(p.data)
            && !pass(table)
        {
            return;
        }
    }
}

/// The setting that picks the theme: a `Setting` document with this key and the
/// value `"dark"` or `"light"`. Settings writes it.
pub const THEME_KEY: &str = "appearance.theme";
/// The setting that turns transitions off: value `true` or `false`.
pub const MOTION_KEY: &str = "appearance.reduce_motion";
/// The setting that draws windows into buffers of their own (see
/// [`crate::buffered`]): value `true` or `false`.
pub const BUFFERED_KEY: &str = "display.buffered_windows";
/// While buffered, copy opaque parts of buffers without blending: `true` or `false`.
pub const BUFFERED_OPAQUE_KEY: &str = "display.buffered_opaque";
/// While buffered, draw a window being resized straight onto the screen: `true` or
/// `false`.
pub const BUFFERED_DIRECT_RESIZE_KEY: &str = "display.buffered_direct_resize";
/// The setting that lets the next frame's CPU work overlap this one's GPU work: the
/// KMS backend flips to a frame once it's submitted, and the kernel waits for the
/// frame's fence. `true` or `false`; on without it, and only where the GPU's driver
/// makes fences and the display takes them (see [`crate::backend::Options::gpu_overlap`]).
pub const GPU_OVERLAP_KEY: &str = "display.gpu_overlap";
/// The setting that has frames start as late as they can ([`crate::pacing`]).
pub const LATE_INPUT_KEY: &str = "display.late_input";
/// The setting that shows the desktop frame on an overlay plane, over the
/// background on the primary plane (KMS only, #108): `true` or `false`; on
/// without it (where the display can't, frames stay on the primary plane).
pub const BACKGROUND_PLANE_KEY: &str = "display.background_plane";
/// The setting that shows sRGB's colours right on a monitor whose own are others (see
/// [`crate::monitor`]): `true` or `false`. Off without it, as it keeps video, dragged
/// windows and the background off their display planes.
pub const COLOR_CORRECTION_KEY: &str = "display.color_correction";
/// The setting that draws a soft shadow under app windows: `true` or `false`. On
/// without it.
pub const WINDOW_SHADOWS_KEY: &str = "display.window_shadows";
/// The setting for how windows minimize: `"genie"` pours them into their entry
/// in the top bar, anything else shrinks them (see [`crate::winanim::MinimizeEffect`]).
pub const MINIMIZE_EFFECT_KEY: &str = "appearance.minimize_effect";
/// The setting that draws window title bars as candy canes (red and white
/// stripes): `true` or `false`. Off without it.
pub const CANDY_CANE_KEY: &str = "appearance.candy_cane_title_bars";
/// The setting that opens the desktop's Apps menu as a pie menu (see
/// [`crate::pie`]) rather than a list: `true` or `false`. Off without it.
pub const PIE_MENU_KEY: &str = "desktop.pie_menu";
/// The setting that tints text by how it's drawn, to check the curve text
/// renderer (see [`crate::curves`]): atlas text blue, curve text orange. `true`
/// or `false`; off without it. Type Lab writes it.
pub const CURVE_OVERLAY_KEY: &str = "display.curve_text_overlay";
/// The setting for the size text is drawn from its curves at and above, in
/// physical pixels: a number (`0` for all of it). [`crate::curves::THRESHOLD`]
/// without it. Type Lab writes it, to compare the two ways.
pub const CURVE_FROM_KEY: &str = "display.curve_text_from";
/// The setting that turns the scroll wheel around (scrolling down moves the
/// content down, as on a touchpad): `true` or `false`. Off without it.
pub const REVERSE_SCROLL_KEY: &str = "input.reverse_scroll";
/// The setting for how long an app has to answer when it's asked to close a window
/// or quit, in milliseconds, before the system does it (see
/// [`crate::desktop::close_grace_from`]).
pub const CLOSE_GRACE_KEY: &str = "window.close_grace_ms";
/// The setting for how far the scroll wheel scrolls, as a multiple of its usual
/// step: a number from [`crate::input::SCROLL_SPEEDS`]'s least to its most. 1 without it.
pub const SCROLL_SPEED_KEY: &str = "input.scroll_speed";

/// The setting that makes Caps Lock another Control key: `true` or `false`. Off
/// without it. On a device only (the hosted window gets its keys from the OS).
pub const CAPS_LOCK_CTRL_KEY: &str = "input.caps_lock_is_control";
/// The setting for how long a key is held before it repeats, in milliseconds
/// (see [`crate::key_repeat`]). On a device only, as Caps Lock's is.
pub const KEY_REPEAT_DELAY_KEY: &str = "input.key_repeat_delay";
/// The setting for how many times a second a held key repeats.
pub const KEY_REPEAT_RATE_KEY: &str = "input.key_repeat_rate";
/// The setting for how fast a mouse moves the pointer: a number from
/// [`crate::input::POINTER_SPEEDS`]'s least to its most, 0 being usual. Each
/// device's own without it. On a device only (the OS moves the hosted window's
/// pointer).
pub const POINTER_SPEED_KEY: &str = "input.pointer_speed";
/// The setting for whether moving a mouse faster moves the pointer further:
/// `"adaptive"` (it does) or `"flat"`. Each device's own without it. On a device
/// only, as the pointer's speed is.
pub const POINTER_ACCELERATION_KEY: &str = "input.pointer_acceleration";
/// The setting for tapping a touchpad to click: `true` or `false`. On without it. On
/// a device only (the OS reads the hosted window's touchpad).
pub const TAP_TO_CLICK_KEY: &str = "input.tap_to_click";
/// The setting for the time zone the clock shows: an IANA name, such as
/// `"Europe/Paris"`. The device's own (`/etc/localtime`) without it. Passed on to
/// session too, so the apps it starts from then on see it as `TZ`.
pub const TIME_ZONE_KEY: &str = "time.zone";
/// The setting for where the device is (Settings > Location, for the weather):
/// `{"name", "latitude", "longitude", ...}`. The globe background faces it.
pub const LOCATION_KEY: &str = "location.place";
/// The setting for the language apps format dates and numbers, and sort text,
/// in: a BCP 47 tag, such as `"de-DE"`. `en-US` without it. Passed on to
/// session, so the apps it starts from then on see it as `LANG`.
pub const LANGUAGE_KEY: &str = "language.locale";
/// The setting for how much heavier dark text is drawn ([`crate::curves::boost`]): 0,
/// as it is, to 2. [`crate::curves::DEFAULT_WEIGHT`] without it.
pub const TEXT_WEIGHT_KEY: &str = "appearance.text_weight";

/// The weight that the text weight setting's `value` means: the default without a number.
pub fn text_weight(value: Option<&serde_json::Value>) -> f32 {
    use crate::curves::{DEFAULT_WEIGHT, MAX_WEIGHT};
    value.and_then(serde_json::Value::as_f64).map_or(DEFAULT_WEIGHT, |v| (v as f32).clamp(0.0, MAX_WEIGHT))
}
/// The setting for the weight regular text is drawn at, a number from 300 to 700
/// ([`crate::fonts::drawn_weight`]). 400, the fonts' own, without it.
pub const FONT_WEIGHT_KEY: &str = "appearance.font_weight";

/// The weight that the font weight setting's `value` means, in whole steps: 400 without
/// a number.
pub fn font_weight(value: Option<&serde_json::Value>) -> u16 {
    use crate::fonts::{FONT_WEIGHT_STEP, FONT_WEIGHTS};
    let Some(v) = value.and_then(serde_json::Value::as_f64) else { return 400 };
    let step = f64::from(FONT_WEIGHT_STEP);
    ((v / step).round() * step).clamp(f64::from(*FONT_WEIGHTS.start()), f64::from(*FONT_WEIGHTS.end())) as u16
}

/// The setting for how long without input before the display sleeps by itself: a
/// whole number of minutes, `0` for never. [`crate::sleep::DEFAULT_AFTER`] without it.
pub const SLEEP_AFTER_KEY: &str = "display.sleep_after_minutes";

/// The setting for how long without input before a laptop on battery sleeps, the whole
/// machine: whole minutes, `0` for never. [`crate::idle::DEFAULT_AFTER`] without it.
pub const IDLE_SLEEP_KEY: &str = "power.sleep_after_minutes";

/// A setting that's on or off, and the call each change to it makes.
type Switch = (&'static str, fn(bool) -> Call);

/// The settings that are on or off.
const SWITCHES: [Switch; 15] = [
    (MOTION_KEY, |on| Call::ReduceMotion { on }),
    (BUFFERED_KEY, |on| Call::BufferedWindows { on }),
    (BUFFERED_OPAQUE_KEY, |on| Call::BufferedOpaque { on }),
    (BUFFERED_DIRECT_RESIZE_KEY, |on| Call::BufferedDirectResize { on }),
    (GPU_OVERLAP_KEY, |on| Call::GpuOverlap { on }),
    (LATE_INPUT_KEY, |on| Call::LateInput { on }),
    (COLOR_CORRECTION_KEY, |on| Call::ColorCorrection { on }),
    (WINDOW_SHADOWS_KEY, |on| Call::WindowShadows { on }),
    (REVERSE_SCROLL_KEY, |on| Call::ReverseScroll { on }),
    (CAPS_LOCK_CTRL_KEY, |on| Call::CapsLockControl { on }),
    (TAP_TO_CLICK_KEY, |on| Call::TapToClick { on }),
    (CANDY_CANE_KEY, |on| Call::CandyCaneTitleBars { on }),
    (PIE_MENU_KEY, |on| Call::PieMenu { on }),
    (CURVE_OVERLAY_KEY, |on| Call::CurveTextOverlay { on }),
    (BACKGROUND_PLANE_KEY, |on| Call::BackgroundPlane { on }),
];

/// A name setting's value (`time.zone`'s zone, `language.locale`'s tag): a
/// non-empty string, or `None` (the default) for anything else.
fn name_setting(value: Option<&serde_json::Value>) -> Option<String> {
    value.and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// The `location.place` setting's latitude and longitude, if it holds a place.
fn place_setting(value: Option<&serde_json::Value>) -> Option<(f32, f32)> {
    let v = value?;
    let deg = |k: &str, max: f64| v.get(k)?.as_f64().filter(|d| d.is_finite() && d.abs() <= max);
    Some((deg("latitude", 90.0)? as f32, deg("longitude", 180.0)? as f32))
}

/// Follow the appearance and display settings (the theme, reduce motion, buffered
/// windows and how) with a live query, passing each change to the frame loop.
/// Without a setting, things stay as the compositor started (`--theme`,
/// `--buffered`...). If dbd isn't there (yet, or any more), try again a little later.
async fn follow_theme(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::db::WatchEvent;
    let keys: Vec<&str> = [
        THEME_KEY,
        crate::background::KEY,
        crate::background::GRAIN_KEY,
        SLEEP_AFTER_KEY,
        IDLE_SLEEP_KEY,
        crate::night::KEY,
        crate::panel::BRIGHTNESS_KEY,
        crate::panel::GAMMA_KEY,
        CURVE_FROM_KEY,
        TEXT_WEIGHT_KEY,
        FONT_WEIGHT_KEY,
        SCROLL_SPEED_KEY,
        KEY_REPEAT_DELAY_KEY,
        KEY_REPEAT_RATE_KEY,
        POINTER_SPEED_KEY,
        POINTER_ACCELERATION_KEY,
        CLOSE_GRACE_KEY,
        MINIMIZE_EFFECT_KEY,
        TIME_ZONE_KEY,
        LOCATION_KEY,
        LANGUAGE_KEY,
    ]
    .into_iter()
    .chain(SWITCHES.iter().map(|(k, _)| *k))
    .collect();
    let query = serde_json::json!({"type": "Setting", "where": {"key": {"$in": keys}}});
    let mut warned = false;
    loop {
        let mut stream = match bus.request_stream("db", "watch", query.clone()).await {
            Ok(s) => s,
            Err(e) => {
                if !warned {
                    log::warn!("bus: cannot follow the theme setting yet: {e}");
                    warned = true;
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                continue;
            }
        };
        // The setting's documents, by id (there should be one).
        let mut docs = bus_client::live::Docs::new();
        let mut last_dark: Option<bool> = None;
        // The background's value as last passed on; `Some(None)` for none.
        let mut last_background: Option<Option<serde_json::Value>> = None;
        let mut last_grain: Option<f32> = None;
        let mut last_sleep_after: Option<Option<std::time::Duration>> = None;
        let mut last_idle_sleep: Option<Option<std::time::Duration>> = None;
        let mut last_curve_from: Option<Option<f32>> = None;
        let mut last_text_weight: Option<f32> = None;
        let mut last_font_weight: Option<u16> = None;
        let mut font_weight_rest = Rest::default();
        let mut last_scroll_speed: Option<f32> = None;
        let mut last_close_grace = None;
        let mut last_minimize = None;
        let mut last_key_repeat: Option<(std::time::Duration, f32)> = None;
        let mut last_pointer_motion: Option<crate::input::PointerMotion> = None;
        let mut last_zone: Option<Option<String>> = None;
        let mut last_place: Option<Option<(f32, f32)>> = None;
        let mut last_night: Option<crate::night::Setting> = None;
        let mut last_brightness: Option<(Option<u8>, Option<String>)> = None;
        let mut last_gamma: Option<f32> = None;
        let mut last_language: Option<Option<String>> = None;
        let mut last: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
        while let Some(Ok(part)) = stream.next().await {
            let Ok(event) = serde_json::from_value::<WatchEvent>(part) else { continue };
            bus_client::live::apply(&mut docs, event);
            // For each key, the most recently changed document decides.
            let latest = |key: &str| {
                docs.values()
                    .filter(|d| d.data.get("key") == Some(&serde_json::json!(key)))
                    .max_by_key(|d| d.updated)
            };
            let dark = latest(THEME_KEY).map(|d| d.data.get("value") == Some(&serde_json::json!("dark")));
            let mut sent = Vec::new();
            if let Some(dark) = dark
                && last_dark != Some(dark)
            {
                last_dark = Some(dark);
                sent.push(Call::Theme { dark });
            }
            let background = latest(crate::background::KEY).and_then(|d| d.data.get("value").cloned());
            if last_background.as_ref() != Some(&background) {
                last_background = Some(background.clone());
                sent.push(Call::Background { value: background });
            }
            let grain = crate::background::grain_from(
                latest(crate::background::GRAIN_KEY).and_then(|d| d.data.get("value")),
            );
            if last_grain != Some(grain) {
                last_grain = Some(grain);
                sent.push(Call::BackgroundGrain { grain });
            }
            // Without the document (or once it's removed), the default.
            let after = crate::sleep::after_from(latest(SLEEP_AFTER_KEY).and_then(|d| d.data.get("value")));
            if last_sleep_after != Some(after) {
                last_sleep_after = Some(after);
                sent.push(Call::SleepAfter { after });
            }
            let after = crate::idle::after_from(latest(IDLE_SLEEP_KEY).and_then(|d| d.data.get("value")));
            if last_idle_sleep != Some(after) {
                last_idle_sleep = Some(after);
                sent.push(Call::IdleSleep { after });
            }
            // Without the document, or with a value that isn't a size, the default.
            let from = latest(CURVE_FROM_KEY)
                .and_then(|d| d.data.get("value"))
                .and_then(serde_json::Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| v as f32);
            if last_curve_from != Some(from) {
                last_curve_from = Some(from);
                sent.push(Call::CurveTextFrom { px: from });
            }
            let weight = text_weight(latest(TEXT_WEIGHT_KEY).and_then(|d| d.data.get("value")));
            if last_text_weight != Some(weight) {
                last_text_weight = Some(weight);
                sent.push(Call::TextWeight { weight });
            }
            let weight = font_weight(latest(FONT_WEIGHT_KEY).and_then(|d| d.data.get("value")));
            if last_font_weight != Some(weight) {
                let call = Call::FontWeight { weight };
                match last_font_weight.replace(weight) {
                    None => sent.push(call),
                    Some(_) => font_weight_rest.send(call, &calls, &wake),
                }
            }
            let speed =
                crate::input::scroll_speed(latest(SCROLL_SPEED_KEY).and_then(|d| d.data.get("value")));
            if last_scroll_speed != Some(speed) {
                last_scroll_speed = Some(speed);
                sent.push(Call::ScrollSpeed { speed });
            }
            let repeat = (
                crate::key_repeat::delay_from(latest(KEY_REPEAT_DELAY_KEY).and_then(|d| d.data.get("value"))),
                crate::key_repeat::rate_from(latest(KEY_REPEAT_RATE_KEY).and_then(|d| d.data.get("value"))),
            );
            if last_key_repeat != Some(repeat) {
                last_key_repeat = Some(repeat);
                sent.push(Call::KeyRepeat { delay: repeat.0, rate: repeat.1 });
            }
            let motion = crate::input::PointerMotion::from_settings(
                latest(POINTER_SPEED_KEY).and_then(|d| d.data.get("value")),
                latest(POINTER_ACCELERATION_KEY).and_then(|d| d.data.get("value")),
            );
            if last_pointer_motion != Some(motion) {
                last_pointer_motion = Some(motion);
                sent.push(Call::PointerMotion { motion });
            }
            let grace =
                crate::desktop::close_grace_from(latest(CLOSE_GRACE_KEY).and_then(|d| d.data.get("value")));
            if last_close_grace != Some(grace) {
                last_close_grace = Some(grace);
                sent.push(Call::CloseGrace { grace });
            }
            let how = crate::winanim::MinimizeEffect::from_setting(
                latest(MINIMIZE_EFFECT_KEY).and_then(|d| d.data.get("value")),
            );
            if last_minimize != Some(how) {
                last_minimize = Some(how);
                sent.push(Call::MinimizeEffect { how });
            }
            let zone = name_setting(latest(TIME_ZONE_KEY).and_then(|d| d.data.get("value")));
            if last_zone.as_ref() != Some(&zone) {
                last_zone = Some(zone.clone());
                // Apps started from now on run in it too.
                let params = serde_json::json!({ "zone": zone });
                if let Err(e) = bus
                    .request(protocol::session::SERVICE, protocol::session::method::TIME_ZONE, params)
                    .await
                {
                    log::warn!("bus: cannot tell session the time zone: {e}");
                }
                sent.push(Call::TimeZone { name: zone });
            }
            let place = place_setting(latest(LOCATION_KEY).and_then(|d| d.data.get("value")));
            if last_place != Some(place) {
                last_place = Some(place);
                sent.push(Call::Location { at: place });
            }
            // After the zone and the place, which its schedule goes by.
            let night = crate::night::Setting::from_value(
                latest(crate::night::KEY).and_then(|d| d.data.get("value")),
            );
            if last_night != Some(night) {
                last_night = Some(night);
                sent.push(Call::NightShift { setting: night });
            }
            let doc = latest(crate::panel::BRIGHTNESS_KEY);
            let percent = crate::panel::brightness_from(doc.and_then(|d| d.data.get("value")));
            let brightness = (percent, doc.map(|d| d.id.clone()));
            if last_brightness.as_ref() != Some(&brightness) {
                last_brightness = Some(brightness.clone());
                sent.push(Call::Brightness { percent: brightness.0, doc: brightness.1 });
            }
            let gamma =
                crate::panel::gamma_from(latest(crate::panel::GAMMA_KEY).and_then(|d| d.data.get("value")));
            if last_gamma != Some(gamma) {
                last_gamma = Some(gamma);
                sent.push(Call::Gamma { gamma });
            }
            // Only session needs this one.
            let language = name_setting(latest(LANGUAGE_KEY).and_then(|d| d.data.get("value")));
            if last_language.as_ref() != Some(&language) {
                last_language = Some(language.clone());
                let params = serde_json::json!({ "locale": language });
                if let Err(e) =
                    bus.request(protocol::session::SERVICE, protocol::session::method::LANGUAGE, params).await
                {
                    log::warn!("bus: cannot tell session the language: {e}");
                }
            }
            for (key, call) in SWITCHES {
                if let Some(on) = latest(key).map(|d| d.data.get("value") == Some(&serde_json::json!(true)))
                    && last.insert(key, on) != Some(on)
                {
                    sent.push(call(on));
                }
            }
            for call in sent {
                if calls.send(call).is_err() {
                    return;
                }
                wake();
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

/// How long a dragged slider's value rests before a costly change is made for it.
const REST: std::time::Duration = std::time::Duration::from_millis(150);

/// Passes on the last of a run of calls once none has come for [`REST`]. A new font
/// weight shapes and lays out all the text on screen, some frames' worth of work: done
/// for each step of a drag, the slider would stutter.
#[derive(Default)]
struct Rest(Option<tokio::task::JoinHandle<()>>);

impl Rest {
    fn send(&mut self, call: Call, calls: &mpsc::Sender<Call>, wake: &Arc<dyn Fn() + Send + Sync>) {
        let (calls, wake) = (calls.clone(), wake.clone());
        let task = tokio::spawn(async move {
            tokio::time::sleep(REST).await;
            if calls.send(call).is_ok() {
                wake();
            }
        });
        if let Some(before) = self.0.replace(task) {
            before.abort();
        }
    }
}

/// Follow the `StyleSheet` documents (edits to the system's and apps' sheets) with
/// a live query, passing the newest per target to the frame loop whenever one
/// changes, so a sheet being edited restyles the screen as it's typed.
async fn follow_style_sheets(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::db::Doc;
    let query = serde_json::json!({"type": protocol::scene::STYLE_SHEET_TYPE});
    let mut last: Option<Vec<(String, String)>> = None;
    bus_client::live::follow(&bus, query, |docs| {
        let mut newest: std::collections::BTreeMap<String, &Doc> = std::collections::BTreeMap::new();
        for d in docs.values() {
            let Some(target) = d.data.get("target").and_then(serde_json::Value::as_str) else { continue };
            if newest.get(target).is_none_or(|o| o.updated < d.updated) {
                newest.insert(target.to_owned(), d);
            }
        }
        let sheets: Vec<(String, String)> = newest
            .into_iter()
            .map(|(t, d)| (t, d.data.get("css").and_then(serde_json::Value::as_str).unwrap_or("").to_owned()))
            .collect();
        if last.as_ref() != Some(&sheets) {
            last = Some(sheets.clone());
            if calls.send(Call::StyleSheets { sheets }).is_err() {
                return ControlFlow::Break(());
            }
            wake();
        }
        ControlFlow::Continue(())
    })
    .await;
}

/// Follow the keys installed apps' packages give their actions (an `App`
/// document's `keymap`), passing them all to the frame loop whenever they change.
async fn follow_app_keymaps(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    let query = serde_json::json!({"type": "App", "fields": ["id", "keymap"], "limit": 1000});
    let mut last: Option<Vec<(String, Bindings)>> = None;
    bus_client::live::follow(&bus, query, |docs| {
        let mut keymaps: Vec<(String, Bindings)> = docs.values().filter_map(app_keymap).collect();
        keymaps.sort_by(|a, b| a.0.cmp(&b.0));
        if last.as_ref() != Some(&keymaps) {
            last = Some(keymaps.clone());
            if calls.send(Call::AppKeymaps { keymaps }).is_err() {
                return ControlFlow::Break(());
            }
            wake();
        }
        ControlFlow::Continue(())
    })
    .await;
}

/// Follow the user's keymap profiles, which one is in use, and what they set for
/// each keyboard and macro pad, passing them all to the frame loop whenever they
/// change.
async fn follow_keymaps(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use crate::desktop::{DEVICE_PREFIX, KEYMAP_CHOSEN_KEY, KEYMAP_PROFILE_PREFIX};
    // Everything that starts with a prefix: '0' comes after '/'.
    let starts = |prefix: &str| serde_json::json!({"$gte": prefix, "$lt": prefix.replace('/', "0")});
    let query = serde_json::json!({"type": "Setting", "limit": 1000, "where": {"$or": [
        {"key": KEYMAP_CHOSEN_KEY},
        {"key": starts(KEYMAP_PROFILE_PREFIX)},
        {"key": starts(DEVICE_PREFIX)},
    ]}});
    bus_client::live::follow(&bus, query, |docs| {
        for call in keymaps(docs.values()) {
            if calls.send(call).is_err() {
                return ControlFlow::Break(());
            }
        }
        wake();
        ControlFlow::Continue(())
    })
    .await;
}

/// What keymap settings say, the newest of any that are there twice.
fn keymaps<'a>(docs: impl Iterator<Item = &'a protocol::db::Doc>) -> [Call; 2] {
    use crate::desktop::{DEVICE_PREFIX, KEYMAP_CHOSEN_KEY, KEYMAP_PROFILE_PREFIX};
    let mut newest: std::collections::BTreeMap<&str, &protocol::db::Doc> = std::collections::BTreeMap::new();
    for d in docs {
        let Some(key) = d.data.get("key").and_then(serde_json::Value::as_str) else { continue };
        if newest.get(key).is_none_or(|o| o.updated < d.updated) {
            newest.insert(key, d);
        }
    }
    let chosen = newest.remove(KEYMAP_CHOSEN_KEY);
    let devices = newest.iter().filter_map(|(key, d)| {
        let id = key.strip_prefix(DEVICE_PREFIX)?;
        let (keys, problems) = protocol::pad::DeviceKeys::read(d.data.get("value")?);
        for p in problems {
            log::warn!("bus: the keys of {id}: left out: {p}");
        }
        Some((id.to_owned(), keys))
    });
    let devices = Call::DeviceKeys { keys: devices.collect() };
    let profiles = newest.iter().filter_map(|(key, d)| {
        let name = key.strip_prefix(KEYMAP_PROFILE_PREFIX).filter(|n| protocol::keymap::profile_name(n))?;
        let (profile, problems) = Profile::read(name, d.data.get("value")?);
        for p in problems {
            log::warn!("bus: the {name} keymap: left out: {p}");
        }
        Some(profile)
    });
    let keymaps = Call::Keymaps {
        profiles: profiles.collect(),
        chosen: chosen.and_then(|d| Some(d.data.get("value")?.as_str()?.to_owned())),
        doc: chosen.map(|d| d.id.clone()),
    };
    [keymaps, devices]
}

/// The keys an `App` document has, by its app's id. Ones an app may not have
/// are refused when it's installed, and again here.
fn app_keymap(doc: &protocol::db::Doc) -> Option<(String, Bindings)> {
    let id = doc.data.get("id")?.as_str()?;
    let keymap = doc.data.get("keymap").filter(|v| !v.is_null())?;
    let checked = serde_json::from_value::<Bindings>(keymap.clone())
        .map_err(|e| e.to_string())
        .and_then(|b| b.check_app(id).map(|()| b));
    match checked {
        Ok(b) => Some((id.to_owned(), b)),
        Err(e) => {
            log::warn!("bus: {id}'s keymap is left out: {e}");
            None
        }
    }
}

/// Follow what audiod is playing, for the top bar's media control: each part of
/// its `watch` stream goes to the frame loop, and `None` when the stream ends
/// (audiod stopped or restarted), so the control hides until it's back. If audiod
/// isn't there (yet, or any more), try again a little later.
async fn follow_audio(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::audio::{self, AudioStatus};
    let mut warned = false;
    loop {
        match bus.request_stream(audio::SERVICE, audio::method::WATCH, serde_json::json!({})).await {
            Ok(mut parts) => {
                log::info!("media: following audiod");
                warned = false;
                while let Some(Ok(part)) = parts.next().await {
                    let Ok(status) = serde_json::from_value::<AudioStatus>(part) else { continue };
                    if calls.send(Call::Audio(Some(Box::new(status)))).is_err() {
                        return;
                    }
                    wake();
                }
                if calls.send(Call::Audio(None)).is_err() {
                    return;
                }
                wake();
            }
            Err(e) if !warned => {
                log::info!("media: audiod isn't there yet: {e}");
                warned = true;
            }
            Err(_) => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

/// Follow whether backups need looking at, for the top bar's notice: what backupd says
/// of the places they go. While it isn't there, what it last said stands.
async fn follow_backups(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::backup::{self, BackupStatus};
    let mut told = false;
    loop {
        if let Ok(mut parts) =
            bus.request_stream(backup::SERVICE, backup::method::WATCH, serde_json::json!({})).await
        {
            while let Some(Ok(part)) = parts.next().await {
                let Ok(status) = serde_json::from_value::<BackupStatus>(part) else { continue };
                let problem = status.places.iter().any(|p| p.problem.is_some());
                // Its status also changes with every bit of progress.
                if problem == told {
                    continue;
                }
                told = problem;
                if calls.send(Call::BackupProblem(problem)).is_err() {
                    return;
                }
                wake();
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    }
}

/// Follow the battery for the top bar, from sysmond, which says so only when it changes.
/// The frame loop hears of it only when the bar would look different: the watts change
/// all the time. While sysmond isn't there, what it last said stands.
async fn follow_battery(bus: Client, calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    use protocol::sysmon::{self, BatteryStatus};
    let mut told = None;
    loop {
        if let Ok(mut parts) =
            bus.request_stream(sysmon::SERVICE, sysmon::method::BATTERY, serde_json::Value::Null).await
        {
            while let Some(Ok(part)) = parts.next().await {
                let Ok(status) = serde_json::from_value::<BatteryStatus>(part) else { continue };
                let shown = status.battery.as_ref().map(crate::battery::shown);
                if shown == told {
                    continue;
                }
                told = shown;
                if calls.send(Call::Battery(shown)).is_err() {
                    return;
                }
                wake();
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    }
}

/// Where documents are kept on a device.
const DATA: &str = "/data";

/// Tell the frame loop when the disk documents are kept on becomes nearly full, and
/// when it no longer is: looked at once a minute, on a device only.
async fn follow_disk(calls: mpsc::Sender<Call>, wake: Arc<dyn Fn() + Send + Sync>) {
    let data = std::path::Path::new(DATA);
    if !data.join("etc").is_dir() {
        return;
    }
    let mut low = false;
    loop {
        if let Some((total, free)) = crate::disk_space::space(data) {
            let now = crate::disk_space::is_low(low, total, free);
            if now != low {
                low = now;
                log::info!(
                    "disk: {} MB of {} MB free; the notice is {}",
                    free >> 20,
                    total >> 20,
                    if low { "shown" } else { "hidden" }
                );
                if calls.send(Call::DiskLow(low)).is_err() {
                    return;
                }
                wake();
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// Have importd make a picture the user took of the screen one of their photos: a
/// [`crate::desktop::KeptShot`].
async fn keep_shot(
    bus: &Client,
    job: Box<crate::desktop::KeepShotJob>,
) -> Result<serde_json::Value, protocol::bus::BusError> {
    use protocol::import;
    let failed = |message: String| protocol::bus::BusError { code: "unavailable".into(), message };
    let made = tokio::task::spawn_blocking(move || {
        let made = job.run()?;
        let fd = bus_client::service::memory_file(&made.png)
            .map_err(|e| protocol::bus::BusError { code: "unavailable".into(), message: e.to_string() })?;
        Ok((made.name, fd, made.width, made.height))
    });
    let (name, fd, width, height) = made.await.map_err(|e| failed(e.to_string()))??;
    let params = serde_json::json!(import::OpenFileParams { name, from: "Screenshot".into() });
    let reply = bus
        .request_with(import::SERVICE, import::method::SAVE_CAPTURE, params, vec![fd], None)
        .await
        .map_err(bus_error)?;
    let saved = serde_json::from_value(reply.result).map_err(|e| failed(e.to_string()))?;
    Ok(serde_json::json!(crate::desktop::KeptShot { saved, width, height }))
}

/// Have importd make a recording of the screen a `Video`, once it's all written.
async fn keep_film(
    bus: &Client,
    job: crate::desktop::FilmJob,
) -> Result<serde_json::Value, protocol::bus::BusError> {
    use protocol::import;
    let failed = |message: String| protocol::bus::BusError { code: "unavailable".into(), message };
    let written = tokio::task::spawn_blocking(move || job.film.wait());
    let file = written.await.map_err(|e| failed(e.to_string()))?.map_err(failed)?;
    let params =
        serde_json::json!(import::OpenFileParams { name: job.name, from: "Screen Recording".into() });
    let reply = bus
        .request_with(import::SERVICE, import::method::SAVE_CAPTURE, params, vec![file.into()], None)
        .await
        .map_err(bus_error)?;
    Ok(reply.result)
}

/// Blob `hash`'s bytes, read from the descriptor `get_blob` answers with. For
/// an app's image, `db` checks the app may read it.
async fn export(
    bus: &Client,
    job: Box<crate::desktop::ExportJob>,
) -> Result<serde_json::Value, protocol::bus::BusError> {
    let failed =
        |message: String| protocol::bus::BusError { code: protocol::bus::code::BAD_REQUEST.into(), message };
    let made = tokio::task::spawn_blocking(move || job.run()).await.map_err(|e| failed(e.to_string()))?;
    let made = made.map_err(failed)?;
    let bytes = made.bytes.len() as u64;
    let blob = bus_client::service::put_blob(bus, made.bytes).await.map_err(failed)?;
    let left_out = made
        .left_out
        .into_iter()
        .map(|(what, count)| protocol::scene::LeftOut { what: what.to_owned(), count })
        .collect();
    Ok(serde_json::json!(protocol::scene::ExportCanvasResult { blob, bytes, left_out }))
}

pub(crate) async fn fetch_blob(bus: &Client, hash: &str, app: Option<&str>) -> Result<Vec<u8>, String> {
    let mut params = serde_json::json!({"hash": hash});
    if let Some(app) = app {
        params["as"] = app.into();
    }
    let reply =
        bus.request_with("db", "get_blob", params, Vec::new(), None).await.map_err(|e| e.to_string())?;
    let fd = reply.fds.into_iter().next().ok_or("get_blob sent no descriptor")?;
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::from(fd)
            .take(crate::image::MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > crate::image::MAX_BYTES {
            return Err("the file is too big".into());
        }
        Ok(bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The most JSON a held page tree may be: as much as any `doc` could be.
const MAX_TREE_BYTES: u64 = 64 * 1024 * 1024;

/// The page tree `id` that `service` holds, for `app`: its JSON comes as a
/// descriptor, and is read and parsed here, off the frame loop's thread
/// (a long page's is a megabyte and more).
pub(crate) async fn fetch_tree(
    bus: &Client,
    service: &str,
    id: &str,
    app: Option<&str>,
) -> Result<Box<simplehtml::Doc>, String> {
    let mut params = serde_json::json!({"id": id});
    if let Some(app) = app {
        params["as"] = app.into();
    }
    let reply =
        bus.request_with(service, "tree", params, Vec::new(), None).await.map_err(|e| e.to_string())?;
    let fd = reply.fds.into_iter().next().ok_or("tree sent no descriptor")?;
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::from(fd)
            .take(MAX_TREE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_TREE_BYTES {
            return Err("the tree is too big".into());
        }
        serde_json::from_slice(&bytes).map(Box::new).map_err(|e| format!("html: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn connect_and_claim(socket: Option<std::path::PathBuf>) -> Result<Client, String> {
    let bus = match socket {
        Some(path) => Client::connect(path).await,
        None => Client::connect_default().await,
    }
    .map_err(|e| e.to_string())?;
    bus.claim(SERVICE).await.map_err(|e| format!("cannot claim {SERVICE}: {e}"))?;
    Ok(bus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn of_a_run_of_calls_the_last_is_passed_on_once_it_rests() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (tx, rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        rt.block_on(async {
            let mut rest = Rest::default();
            for weight in [425, 450, 475] {
                rest.send(Call::FontWeight { weight }, &tx, &wake);
                tokio::task::yield_now().await;
            }
            assert!(rx.try_recv().is_err(), "still moving");
            tokio::time::sleep(REST * 3).await;
        });
        assert!(matches!(rx.try_recv(), Ok(Call::FontWeight { weight: 475 })));
        assert!(rx.try_recv().is_err(), "the others are dropped");
    }

    #[test]
    fn a_font_weight_is_a_whole_step_in_the_range() {
        assert_eq!(font_weight(None), 400);
        assert_eq!(font_weight(Some(&json!("bold"))), 400);
        assert_eq!(font_weight(Some(&json!(525))), 525);
        assert_eq!(font_weight(Some(&json!(511.9))), 500);
        assert_eq!((font_weight(Some(&json!(-5))), font_weight(Some(&json!(1e9)))), (300, 700));
    }

    #[test]
    fn a_chosen_text_weight_wins_over_the_default() {
        use crate::curves::{DEFAULT_WEIGHT, MAX_WEIGHT};
        assert_eq!(text_weight(None), DEFAULT_WEIGHT);
        assert_eq!(text_weight(Some(&json!("heavy"))), DEFAULT_WEIGHT);
        assert_eq!(text_weight(Some(&json!(0))), 0.0, "Normal, chosen");
        assert_eq!(text_weight(Some(&json!(0.7))), 0.7);
        assert_eq!(text_weight(Some(&json!(9))), MAX_WEIGHT);
    }

    /// A bridge with no bus behind it: where to queue calls, what it sends back, and
    /// how often it woke the loop.
    #[allow(clippy::type_complexity)]
    fn bridge() -> (
        Bridge,
        mpsc::Sender<Call>,
        tokio::sync::mpsc::UnboundedReceiver<Out>,
        Arc<std::sync::atomic::AtomicU32>,
    ) {
        let (tx, calls) = mpsc::channel();
        let (out, outs) = tokio::sync::mpsc::unbounded_channel();
        let woken = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let count = woken.clone();
        let wake = Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        (Bridge { calls, out, wake, turns: Default::default() }, tx, outs, woken)
    }

    fn woken(count: &std::sync::atomic::AtomicU32) -> u32 {
        count.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn id(call: Call) -> u64 {
        match call {
            Call::Cancel { id } | Call::Request { id, .. } => id,
            _ => unreachable!(),
        }
    }

    #[test]
    fn requests_are_handled_in_order_until_the_budget_runs_out() {
        let (bridge, tx, _outs, wakes) = bridge();
        for id in 0..5 {
            tx.send(Call::Cancel { id }).unwrap();
        }
        // No time at all still takes one, so a slow request can't block the line; and
        // the loop is woken to come back for the rest.
        let mut seen = Vec::new();
        assert!(bridge.drain(Duration::ZERO, |c| seen.push(id(c))));
        assert_eq!((seen.as_slice(), woken(&wakes)), ([0].as_slice(), 1));
        // Time to spare takes the rest, and there's nothing to come back for.
        assert!(!bridge.drain(Duration::from_secs(60), |c| seen.push(id(c))));
        assert_eq!((seen.as_slice(), woken(&wakes)), ([0, 1, 2, 3, 4].as_slice(), 1));
        assert!(!bridge.drain(Duration::ZERO, |_| unreachable!()));
        // The last one taken as the time runs out isn't "more".
        tx.send(Call::Cancel { id: 9 }).unwrap();
        assert!(!bridge.drain(Duration::ZERO, |_| {}));
        assert_eq!(woken(&wakes), 1);
    }

    #[test]
    fn a_sender_that_never_stops_does_not_hold_the_loop() {
        // A request queued for each one handled: taking them until none are left
        // would never end.
        let (bridge, tx, _outs, wakes) = bridge();
        tx.send(Call::Cancel { id: 0 }).unwrap();
        let mut handled = 0u64;
        let more = bridge.drain(Duration::from_millis(5), |_| {
            handled += 1;
            tx.send(Call::Cancel { id: handled }).unwrap();
        });
        assert!(more && handled > 0);
        assert_eq!(woken(&wakes), 1);
    }

    #[test]
    fn a_sender_with_too_many_waiting_is_told_so_and_others_are_still_heard() {
        let (bridge, tx, mut outs, _wakes) = bridge();
        let ask = |conn: u64, id: u64| Call::Request {
            id,
            from: Some(protocol::Sender::App { app: "org.example.flood".into(), conn }),
            method: "commit".into(),
            params: json!({}),
            stream: false,
        };
        let limit = (crate::turns::AHEAD + crate::turns::WAITING) as u64;
        for n in 0..limit + 3 {
            tx.send(ask(1, n)).unwrap();
        }
        tx.send(ask(2, 9000)).unwrap();
        let mut seen = Vec::new();
        assert!(!bridge.drain(Duration::from_secs(60), |c| seen.push(id(c))));
        // The three over the limit were answered with an error and never handled.
        let refused: Vec<u64> = std::iter::from_fn(|| outs.try_recv().ok())
            .map(|out| match out {
                Out::Respond { id, result: Err(e) } if e.code == BUSY => id,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(refused, [limit, limit + 1, limit + 2]);
        assert_eq!(seen.len() as u64, limit + 1);
        // The other sender's request came after hundreds of the first's and is handled
        // ninth.
        assert_eq!(seen.iter().position(|id| *id == 9000), Some(crate::turns::AHEAD));
    }

    #[test]
    fn a_place_setting_gives_its_latitude_and_longitude() {
        let eugene = json!({"name": "Eugene", "latitude": 44.05207, "longitude": -123.08675, "zone": "America/Los_Angeles"});
        assert_eq!(place_setting(Some(&eugene)), Some((44.05207, -123.08675)));
        assert_eq!(place_setting(None), None);
        assert_eq!(place_setting(Some(&json!({"name": "Nowhere"}))), None);
        assert_eq!(place_setting(Some(&json!({"latitude": 95, "longitude": 0}))), None);
    }
}
