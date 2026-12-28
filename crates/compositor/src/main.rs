//! `compositor` binary.
//!
//! ```text
//! compositor                         # hosted window with the demo scene
//! compositor --continuous            # redraw every vsync to measure frame time
//! compositor --inject                # let tools click and type with inspect_input (off unless given)
//! compositor --windows 40            # the Phase 0 demo's pretend windows (none by default)
//! compositor --screenshot out.png    # render one frame offscreen and exit
//! compositor --screenshot out.png --windows 0 --serve-for 3 --click "Add one"
//!                                    # serve app windows on the bus for 3 s,
//!                                    # pressing the button labelled "Add one"
//!                                    # (or showing that icon: --click x closes)
//!                                    # partway through, then render; --type TEXT
//!                                    # and --key NAME (tab, enter, down, pagedown, cmd+z,
//!                                    # alt+up, ...) are
//!                                    # steps too, spread over the time in order;
//!                                    # --press LABEL, --move DY and --release
//!                                    # drag (a playlist's row, say)
//! compositor --backend kms           # device backend (Linux, feature "kms")
//! compositor --backend kms --card /dev/dri/card1
//! compositor --backend kms --mode 1920x1080
//!                                    # a display mode other than the preferred one
//! compositor --backend kms --scanout copy
//!                                    # how frames reach the display: "direct" renders
//!                                    # into the display's buffers (no copy), "copy"
//!                                    # reads them back and copies; "auto" (the
//!                                    # default) is direct where the GPU can
//! compositor --backend kms --render-height 720
//!                                    # render at most 720 rows and let the display
//!                                    # scale them up (text gets fuzzy); "auto"
//!                                    # means 720 when rendering on the CPU, and
//!                                    # "native" (the default) never scales
//! compositor --backend kms --cursor-sync off
//!                                    # move the cursor with input even during a
//!                                    # drag (it then runs ahead of what it drags);
//!                                    # "on" (the default) moves it with the frames
//! compositor --backend kms --cec off # leave a TV on the HDMI port alone when the
//!                                    # desktop sleeps; "on" (the default) sends it
//!                                    # to standby over HDMI-CEC and back on at wake
//! compositor --backend kms --damage-alias off
//!                                    # draw a partial frame with scissors on the
//!                                    # whole scanout buffer, not through aliases
//!                                    # of its damaged rectangles ("on", the default)
//! compositor --backend kms --video-plane off
//!                                    # draw videos on the GPU, never on an overlay
//!                                    # plane ("on", the default, when nothing covers one)
//! compositor --backend kms --plane-limit 600
//!                                    # let the planes take 600 MHz of the display
//!                                    # controller's clock (what the mode is sure of,
//!                                    # by default): too much turns the monitor black,
//!                                    # so only with someone watching it
//! compositor --backend kms --overlay-windows off
//!                                    # draw the window being dragged, or one opening
//!                                    # or closing, on the GPU, never on an overlay
//!                                    # plane ("on", the default, while nothing
//!                                    # covers it)
//! compositor --backend kms --canvas-plane off
//!                                    # draw a canvas with many children on the GPU,
//!                                    # never on an overlay plane ("on", the default)
//! compositor --backend kms --scroll-plane off
//!                                    # draw every step of scrolling on the GPU, rather
//!                                    # than move an overlay plane ("on", the default)
//! compositor --buffered on           # draw each window into a buffer of its own and
//!                                    # put the screen together from them, so moving
//!                                    # a window draws nothing again; "off" (the
//!                                    # default) draws every window onto the screen.
//!                                    # The display.buffered_windows setting (Settings
//!                                    # > Display), once read, decides
//! compositor --buffered on --buffered-opaque on --buffered-resize direct
//!                                    # while buffered, copy windows' opaque parts
//!                                    # without blending, and draw a window being
//!                                    # resized straight onto the screen ("off" and
//!                                    # "buffered" are the defaults); the
//!                                    # display.buffered_opaque and
//!                                    # display.buffered_direct_resize settings,
//!                                    # once read, decide
//! compositor --backend kms --share-port 5901 --share-fps 15
//!                                    # where viewers connect, and how fast frames
//!                                    # go, once the user turns screen sharing on
//!                                    # (Settings, or share_start on the bus; it's
//!                                    # off at every start): H.264 from the Pi 4's
//!                                    # video hardware, one viewer at a time, each
//!                                    # allowed in a prompt first. 5901 by default;
//!                                    # the rate is 30 by default where the encoder
//!                                    # reads the screen itself, 15 where it's scaled
//! ```

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use compositor::backend::{Options, RenderHeight, Scanout};
use compositor::desktop::Desktop;
use compositor::input::{Input, Key, MediaKey, Mods};
use compositor::{bus, demo, headless};

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut opts = Options::default();
    let mut backend = String::from("hosted");
    let mut screenshot: Option<PathBuf> = None;
    let mut scale = 2.0_f32;
    let mut serve_for = 0.0_f64;
    let mut steps: Vec<Step> = Vec::new();
    let (mut share_port, mut share_fps) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().unwrap_or_else(|| usage(&format!("{name} needs a value")));
        match arg.as_str() {
            "--backend" => backend = value("--backend"),
            "--windows" => {
                opts.windows = value("--windows").parse().unwrap_or_else(|_| usage("bad --windows"))
            }
            "--size" => {
                let v = value("--size");
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage("--size is WxH"));
                opts.width = w.parse().unwrap_or_else(|_| usage("bad --size"));
                opts.height = h.parse().unwrap_or_else(|_| usage("bad --size"));
            }
            "--scale" => scale = value("--scale").parse().unwrap_or_else(|_| usage("bad --scale")),
            "--continuous" => opts.continuous = true,
            "--inject" => opts.inject = true,
            "--card" => opts.card = Some(value("--card")),
            "--mode" => {
                let v = value("--mode");
                let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                opts.mode =
                    Some(size.filter(|&(w, h)| w > 0 && h > 0).unwrap_or_else(|| usage("--mode is WxH")));
            }
            "--scanout" => {
                opts.scanout = Scanout::parse(&value("--scanout"))
                    .unwrap_or_else(|| usage("--scanout is auto, copy or direct"))
            }
            "--render-height" => {
                opts.render_height = RenderHeight::parse(&value("--render-height"))
                    .unwrap_or_else(|| usage("--render-height is auto, native or a number of rows"))
            }
            "--cursor-sync" => {
                opts.cursor_sync = match value("--cursor-sync").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--cursor-sync is on or off"),
                }
            }
            "--cec" => {
                opts.cec = match value("--cec").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--cec is on or off"),
                }
            }
            "--damage-alias" => {
                opts.damage_alias = match value("--damage-alias").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--damage-alias is on or off"),
                }
            }
            "--video-plane" => {
                opts.video_plane = match value("--video-plane").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--video-plane is on or off"),
                }
            }
            "--late-input" => {
                opts.late_input = match value("--late-input").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--late-input is on or off"),
                }
            }
            "--gpu-overlap" => {
                opts.gpu_overlap = match value("--gpu-overlap").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--gpu-overlap is on or off"),
                }
            }
            "--background-plane" => {
                opts.background_plane = match value("--background-plane").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--background-plane is on or off"),
                }
            }
            "--overlay-windows" => {
                opts.overlay_windows = match value("--overlay-windows").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--overlay-windows is on or off"),
                }
            }
            "--plane-limit" => match value("--plane-limit").parse::<f64>() {
                Ok(mhz) if mhz > 0.0 => opts.plane_limit = Some(mhz * 1e6),
                _ => usage("--plane-limit is a clock in MHz"),
            },
            "--canvas-plane" => {
                opts.canvas_plane = match value("--canvas-plane").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--canvas-plane is on or off"),
                }
            }
            "--scroll-plane" => {
                opts.scroll_plane = match value("--scroll-plane").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--scroll-plane is on or off"),
                }
            }
            "--buffered" => {
                opts.buffered = match value("--buffered").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--buffered is on or off"),
                }
            }
            "--buffered-opaque" => {
                opts.buffered_opaque = match value("--buffered-opaque").as_str() {
                    "on" => true,
                    "off" => false,
                    _ => usage("--buffered-opaque is on or off"),
                }
            }
            "--buffered-resize" => {
                opts.buffered_direct_resize = match value("--buffered-resize").as_str() {
                    "direct" => true,
                    "buffered" => false,
                    _ => usage("--buffered-resize is direct or buffered"),
                }
            }
            "--theme" => {
                opts.dark = match value("--theme").as_str() {
                    "dark" => true,
                    "light" => false,
                    _ => usage("--theme is light or dark"),
                }
            }
            "--share" => usage(
                "--share is gone: sharing is off until turned on in Settings; --share-port PORT sets its port",
            ),
            "--share-port" => {
                share_port =
                    Some(value("--share-port").parse::<u16>().unwrap_or_else(|_| usage("bad --share-port")))
            }
            "--share-fps" => {
                let fps = value("--share-fps").parse::<u32>().ok().filter(|&n| n > 0);
                share_fps = Some(fps.unwrap_or_else(|| usage("--share-fps is a number of frames a second")))
            }
            "--screenshot" => screenshot = Some(value("--screenshot").into()),
            "--serve-for" => {
                serve_for = value("--serve-for").parse().unwrap_or_else(|_| usage("bad --serve-for"))
            }
            "--click" => steps.push(Step::Click(value("--click"))),
            "--right-click" => steps.push(Step::RightClick(value("--right-click"))),
            "--click-at" => {
                let at = value("--click-at");
                let xy: Vec<f32> = at.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                let [x, y] = xy[..] else { usage("--click-at takes X,Y") };
                steps.push(Step::ClickAt(x, y));
            }
            "--press" => steps.push(Step::Press(value("--press"))),
            "--move" => {
                steps.push(Step::Move(value("--move").parse().unwrap_or_else(|_| usage("bad --move"))))
            }
            "--move-to" => steps.push(Step::MoveTo(value("--move-to"))),
            "--release" => steps.push(Step::Release),
            "--type" => steps.push(Step::Type(value("--type"))),
            "--scroll" => {
                steps.push(Step::Scroll(value("--scroll").parse().unwrap_or_else(|_| usage("bad --scroll"))))
            }
            "--key" => {
                let name = value("--key");
                if let Some(media) = media_key_named(&name) {
                    steps.push(Step::Media(media));
                } else {
                    let (key, mods) =
                        key_named(&name).unwrap_or_else(|| usage(&format!("unknown key {name}")));
                    steps.push(Step::Key(key, mods))
                }
            }
            "-h" | "--help" => usage(""),
            other => usage(&format!("unknown argument {other}")),
        }
    }

    if let Some(port) = share_port {
        opts.share.port = port;
    }
    opts.share.fps = share_fps;

    let result = if let Some(path) = screenshot {
        take_screenshot(&opts, scale, &path, serve_for, &steps)
    } else {
        match backend.as_str() {
            #[cfg(feature = "hosted")]
            "hosted" => compositor::backend::hosted::run(opts),
            #[cfg(feature = "kms")]
            "kms" => compositor::backend::kms::run(opts),
            other => Err(format!("backend {other:?} is not compiled in").into()),
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("compositor: {e}");
            ExitCode::FAILURE
        }
    }
}

/// One thing the screenshot mode does while it serves the bus.
enum Step {
    /// Press the button (or anything) whose text is this.
    Click(String),
    /// A secondary click on the text that's this, to open its context menu.
    RightClick(String),
    /// A click at this point (logical pixels): inside a text area, say.
    ClickAt(f32, f32),
    /// Hold the button down on the text that's this, to drag it.
    Press(String),
    /// Move the pointer this many pixels down (up if negative), holding what's held.
    Move(f32),
    /// Move the pointer to the middle of the text that's this, holding what's held.
    MoveTo(String),
    /// Let go of what's held.
    Release,
    /// Type this text into whatever has focus.
    Type(String),
    /// A key, with modifiers.
    Key(Key, Mods),
    /// Turn the wheel under the pointer this many pixels.
    Scroll(f32),
    /// A media key.
    Media(MediaKey),
}

/// A media key by name: `play-pause`, `next`, `volume-up` and the like.
fn media_key_named(name: &str) -> Option<MediaKey> {
    Some(match name {
        "play-pause" => MediaKey::PlayPause,
        "pause" => MediaKey::Pause,
        "stop" => MediaKey::Stop,
        "next" => MediaKey::Next,
        "previous" => MediaKey::Previous,
        "volume-up" => MediaKey::VolumeUp,
        "volume-down" => MediaKey::VolumeDown,
        "brightness-up" => MediaKey::BrightnessUp,
        "brightness-down" => MediaKey::BrightnessDown,
        "mute" => MediaKey::Mute,
        _ => return None,
    })
}

/// A key by name, after any modifiers: `enter`, `cmd+z`, `alt+shift+up`. A
/// single character is that character's key.
fn key_named(name: &str) -> Option<(Key, Mods)> {
    let mut mods = Mods::default();
    let mut parts: Vec<&str> = name.split('+').collect();
    let last = parts.pop()?;
    for m in parts {
        match m {
            "cmd" | "logo" => mods.logo = true,
            "ctrl" => mods.ctrl = true,
            "alt" | "option" => mods.alt = true,
            "shift" => mods.shift = true,
            _ => return None,
        }
    }
    let mut chars = last.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return Some((Key::Char(if mods.shift { c.to_ascii_uppercase() } else { c }), mods));
    }
    Some((named_key(last)?, mods))
}

fn named_key(name: &str) -> Option<Key> {
    Some(match name {
        "tab" => Key::Tab,
        "enter" => Key::Enter,
        "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "space" => Key::Char(' '),
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => return None,
    })
}

fn take_screenshot(
    opts: &Options,
    scale: f32,
    path: &Path,
    serve_for: f64,
    steps: &[Step],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut desktop = Desktop::new(opts.width as f32, opts.height as f32);
    desktop.scene.set_dark(opts.dark);
    desktop.scene.apply_all(demo::build(opts.width as f32, opts.height as f32, opts.windows));
    desktop.set_screen(opts.width as f32, opts.height as f32);
    desktop.set_pixel_scale(scale);
    opts.start_buffering(&mut desktop);
    if serve_for > 0.0 {
        serve(&mut desktop, serve_for, steps)?;
    }
    let summary = format!("{} nodes · offscreen", desktop.scene.len());
    desktop.scene.apply(demo::hud(&summary));
    desktop.relayout();
    let started = std::time::Instant::now();
    let buffered = desktop.buffered_windows();
    let img = headless::render_as(&desktop.draw_list(), opts.width, opts.height, scale, buffered)?;
    log::info!("rendered {}x{} in {:?}", img.width, img.height, started.elapsed());
    img.save_png(path)?;
    println!("wrote {}", path.display());
    Ok(())
}

/// Serve app windows on the bus for `secs`, doing each step in turn, spread over
/// the time.
fn serve(desktop: &mut Desktop, secs: f64, steps: &[Step]) -> Result<(), Box<dyn std::error::Error>> {
    let bridge = bus::connect(|| {}).ok_or("--serve-for needs a bus")?;
    let start = std::time::Instant::now();
    let total = std::time::Duration::from_secs_f64(secs);
    let mut pending: Vec<(std::time::Duration, &Step)> = steps
        .iter()
        .enumerate()
        .map(|(i, c)| (total.mul_f64((i + 1) as f64 / (steps.len() + 1) as f64), c))
        .collect();
    pending.reverse();
    while start.elapsed() < total {
        bridge.drain(bus::CALL_BUDGET, |call| bridge.send(desktop.call(call)));
        desktop.tick(std::time::Instant::now());
        if let Some((at, step)) = pending.last()
            && start.elapsed() >= *at
        {
            let inputs: Vec<Input> = match step {
                Step::Click(label) | Step::Press(label) | Step::RightClick(label) | Step::MoveTo(label) => {
                    let list = desktop.draw_list();
                    // By its text, or by the name of the icon it shows ("x" closes a window).
                    let icon = compositor::fonts::icon(label);
                    let found = list.layers.iter().flat_map(|l| &l.texts);
                    match found.into_iter().find(|t| &t.text == label || (icon.is_some() && t.icon == icon)) {
                        Some(t) => {
                            let (x, y) = (t.rect.x + t.rect.w / 2.0, t.rect.y + t.rect.h / 2.0);
                            log::info!("pressing {label:?} at ({x}, {y})");
                            match step {
                                Step::RightClick(_) => vec![
                                    Input::MotionTo { x, y },
                                    Input::Secondary { pressed: true },
                                    Input::Secondary { pressed: false },
                                ],
                                Step::Click(_) => vec![
                                    Input::MotionTo { x, y },
                                    Input::Button { pressed: true },
                                    Input::Button { pressed: false },
                                ],
                                Step::MoveTo(_) => {
                                    // In small steps, as a hand would.
                                    let (fx, fy) = desktop.seat.cursor();
                                    (1..=8)
                                        .map(|i| {
                                            let t = i as f32 / 8.0;
                                            Input::MotionTo { x: fx + (x - fx) * t, y: fy + (y - fy) * t }
                                        })
                                        .collect()
                                }
                                _ => vec![Input::MotionTo { x, y }, Input::Button { pressed: true }],
                            }
                        }
                        None => {
                            log::warn!("no {label:?} on screen");
                            Vec::new()
                        }
                    }
                }
                Step::Move(dy) => {
                    // In small steps, as a hand would.
                    let (x, y) = desktop.seat.cursor();
                    (1..=8).map(|i| Input::MotionTo { x, y: y + dy * i as f32 / 8.0 }).collect()
                }
                Step::Release => vec![Input::Button { pressed: false }],
                Step::ClickAt(x, y) => {
                    log::info!("clicking at ({x}, {y})");
                    vec![
                        Input::MotionTo { x: *x, y: *y },
                        Input::Button { pressed: true },
                        Input::Button { pressed: false },
                    ]
                }
                Step::Type(text) => text
                    .chars()
                    .map(Key::Char)
                    .flat_map(|key| [Input::Key { key, mods: Mods::default() }, Input::KeyUp { key }])
                    .collect(),
                Step::Key(key, mods) => {
                    vec![Input::Key { key: *key, mods: *mods }, Input::KeyUp { key: *key }]
                }
                Step::Scroll(dy) => vec![Input::Scroll { dx: 0.0, dy: *dy }],
                Step::Media(key) => vec![Input::Media(*key)],
            };
            for input in inputs {
                let (_, outs) = desktop.input(input);
                bridge.send(outs);
            }
            pending.pop();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}

fn usage(err: &str) -> ! {
    if !err.is_empty() {
        eprintln!("error: {err}\n");
    }
    eprintln!(
        "usage: compositor [--backend hosted|kms] [--card /dev/dri/cardN] [--mode WxH] [--render-height auto|native|ROWS] [--scanout auto|copy|direct] [--cursor-sync on|off] [--cec on|off] [--damage-alias on|off] [--video-plane on|off] [--plane-limit MHZ] [--overlay-windows on|off] [--canvas-plane on|off] [--scroll-plane on|off] [--gpu-overlap on|off] [--late-input on|off] [--background-plane on|off] [--buffered on|off] [--buffered-opaque on|off] [--buffered-resize direct|buffered] [--share-port PORT] [--share-fps N] [--theme light|dark] [--windows N] [--size WxH]\n                  [--continuous] [--inject] [--screenshot out.png [--scale S] [--serve-for SECS] [--click LABEL | --click-at X,Y | --right-click LABEL | --press LABEL | --move DY | --move-to LABEL | --release | --type TEXT | --key NAME | --key play-pause|next|previous|volume-up|volume-down|mute]...]"
    );
    std::process::exit(if err.is_empty() { 0 } else { 2 })
}
