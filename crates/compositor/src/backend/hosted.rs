//! Hosted backend: the compositor runs inside a normal window (macOS or a Linux
//! desktop) through winit. This is the day-to-day development backend. Apps on the
//! bus open windows in it; the bus thread wakes the event loop with a user event.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::backend::Options;
use crate::bus::{self, Bridge};
use crate::demo;
use crate::desktop::Desktop;
use crate::input::{self, Input, Mods};
use crate::recorder::Recorder;
use crate::render::Renderer;
use crate::scene::Rgba;
use crate::stats::FrameTimer;

/// The bus thread queued requests for the frame loop.
struct Wake;

pub fn run(opts: Options) -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let bridge = bus::connect(move || {
        let _ = proxy.send_event(Wake);
    });
    let mut desktop = Desktop::new(0.0, 0.0);
    desktop.scene.set_dark(opts.dark);
    opts.start_buffering(&mut desktop);
    desktop.allow_injected_input(opts.inject);
    let mut app = App {
        opts,
        gpu: None,
        desktop,
        bridge,
        timer: FrameTimer::default(),
        modifiers: ModifiersState::empty(),
        next_hud: Instant::now(),
        cursor: crate::cursor::Shape::Arrow,
        control_click: false,
        keys: input::KeysDown::default(),
        recorder: None,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

struct Gpu {
    instance: wgpu::Instance,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    /// The window's frames can be copied, for a recording.
    copied: bool,
    // Dropped last: the surface must not outlive its window.
    window: Arc<Window>,
}

struct App {
    opts: Options,
    gpu: Option<Gpu>,
    desktop: Desktop,
    bridge: Option<Bridge>,
    timer: FrameTimer,
    modifiers: ModifiersState,
    next_hud: Instant,
    /// The pointer image the window shows.
    cursor: crate::cursor::Shape,
    /// The left button went down with Control held on a Mac, so it's a
    /// secondary click, and letting it go is too.
    control_click: bool,
    /// The keys down in this window, and what each was when pressed.
    keys: input::KeysDown<winit::keyboard::PhysicalKey>,
    recorder: Option<Recorder>,
}

impl App {
    /// Start or stop recording to match what the user wants, or because it can't go on.
    fn sync_recorder(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        let over = self.recorder.as_ref().is_some_and(Recorder::is_over);
        let wanted = self.desktop.recording();
        if (over || !wanted)
            && let Some(r) = self.recorder.take()
        {
            self.desktop.recorded(r.finish(), over);
        } else if self.recorder.is_none()
            && let Some(part) = self.desktop.recording_to_start()
        {
            let size = (gpu.config.width, gpu.config.height);
            let (dir, sound) = (crate::film::dir(), self.desktop.recorded_sound());
            match Recorder::start(&gpu.device, &gpu.queue, size, part, &dir, sound) {
                Ok(r) => self.recorder = Some(r),
                Err(e) => self.desktop.recording_failed(&e),
            }
        } else {
            return;
        }
        // The frames are copied only meanwhile, and the pointer is in them: not twice.
        gpu.config.usage.set(wgpu::TextureUsages::COPY_SRC, self.recorder.is_some());
        gpu.surface.configure(&gpu.device, &gpu.config);
        self.show_cursor();
        self.desktop.scene.mark_dirty();
    }

    /// Show the window's own cursor, unless it's drawn in the frames or there's none.
    fn show_cursor(&self) {
        if let Some(gpu) = &self.gpu {
            let shown = self.recorder.is_none() && self.cursor != crate::cursor::Shape::Away;
            gpu.window.set_cursor_visible(shown);
        }
    }

    fn logical_size(gpu: &Gpu) -> (f32, f32) {
        let scale = gpu.window.scale_factor() as f32;
        (gpu.config.width as f32 / scale, gpu.config.height as f32 / scale)
    }

    /// Feed one input to the desktop, send apps their events, and redraw if the
    /// scene changed.
    fn input(&mut self, input: Input) {
        let (_, outs) = self.desktop.input(input);
        if let Some(b) = &self.bridge {
            b.send(outs);
        }
        // The system cursor, in the shape the desktop wants (resize arrows at
        // window edges and dividers, an I-beam over text).
        let shape = self.desktop.cursor_shape();
        if shape != self.cursor
            && let Some(gpu) = &self.gpu
        {
            use crate::cursor::Shape;
            use winit::window::CursorIcon;
            gpu.window.set_cursor(match shape {
                Shape::Arrow | Shape::Away => CursorIcon::Default,
                Shape::ResizeEw => CursorIcon::EwResize,
                Shape::ResizeNs => CursorIcon::NsResize,
                Shape::ResizeNwse => CursorIcon::NwseResize,
                Shape::ResizeNesw => CursorIcon::NeswResize,
                Shape::Text => CursorIcon::Text,
                Shape::Hand => CursorIcon::Grab,
                Shape::Link => CursorIcon::Pointer,
                Shape::Cross => CursorIcon::Crosshair,
            });
            self.cursor = shape;
            self.show_cursor();
        }
        self.desktop.follow_pointer();
        if self.desktop.scene.is_dirty()
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
    }

    fn redraw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        if !self.desktop.scene.is_dirty() && !self.opts.continuous {
            return; // frame-level damage tracking: nothing changed, draw nothing
        }
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Some(frame),
            // Other windows cover it: a recording goes on all the same.
            wgpu::CurrentSurfaceTexture::Occluded if self.recorder.is_some() => None,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                gpu.window.request_redraw();
                return;
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface = gpu.instance.create_surface(gpu.window.clone()).expect("recreate surface");
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => panic!("surface validation error"),
        };

        let started = Instant::now();
        let texture = match &frame {
            Some(frame) => frame.texture.clone(),
            None => unseen(&gpu.device, &gpu.config),
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // Asleep (see crate::sleep): a black window, as a turned-off display looks.
        let asleep = self.desktop.asleep();
        let (list, background) = if asleep {
            (crate::scene::DrawList::default(), Rgba::parse("#000000").expect("valid color"))
        } else {
            (self.desktop.draw_list(), Rgba::parse(demo::BACKGROUND).expect("valid color"))
        };
        // Buffered or not (--buffered, then the setting). Each frame is drawn whole
        // here, so a switch needs nothing more.
        if gpu.renderer.buffered() != self.desktop.buffered_windows() {
            gpu.renderer.set_buffered(self.desktop.buffered_windows());
        }
        gpu.renderer.set_buffering(self.desktop.buffering());
        gpu.renderer.set_tint(self.desktop.tint());
        gpu.renderer.set_curve_overlay(self.desktop.curve_overlay());
        gpu.renderer.set_curve_threshold(self.desktop.curve_threshold());
        gpu.renderer.set_text_weight(self.desktop.text_weight());
        let stats = gpu.renderer.render(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &view,
            (gpu.config.width, gpu.config.height),
            gpu.window.scale_factor() as f32,
            &list,
            background,
            // A window surface's buffers have no known age: redraw them whole.
            None,
        );
        if !asleep {
            self.desktop.set_buffer_bytes(gpu.renderer.buffer_bytes_by_root());
        }
        if let Some(r) = &mut self.recorder {
            r.drew(&mut encoder, &texture, self.desktop.recorded_part());
        }
        gpu.queue.submit(Some(encoder.finish()));
        if let Some(frame) = frame {
            gpu.window.pre_present_notify();
            gpu.queue.present(frame);
        }
        self.desktop.scene.clear_dirty();
        self.desktop.set_soft(stats.soft > 0);
        self.timer.record(started.elapsed(), stats.quads, stats.texts);
        // Drawing here is only handing the GPU its work: the cost leaves out the GPU.
        self.desktop.drew_frame(started, started.elapsed());
        self.timer.record_phases(self.desktop.take_phases());

        if self.opts.continuous {
            gpu.window.request_redraw();
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn user_event(&mut self, _: &ActiveEventLoop, _: Wake) {
        let Some(bridge) = &self.bridge else { return };
        // What's left when the time is up comes with the next `Wake`, which `drain` sends.
        let desktop = &mut self.desktop;
        bridge.drain(bus::CALL_BUDGET, |call| bridge.send(desktop.call(call)));
        if self.desktop.scene.is_dirty()
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Moxon — compositor (hosted)")
            .with_inner_size(LogicalSize::new(self.opts.width as f64, self.opts.height as f64));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let gpu = pollster::block_on(init_gpu(window, event_loop));
        let (w, h) = App::logical_size(&gpu);
        log::info!(
            "hosted: {}x{} logical at scale {}, format {:?}",
            w,
            h,
            gpu.window.scale_factor(),
            gpu.config.format
        );
        self.desktop.scene.apply_all(demo::build(w, h, self.opts.windows));
        self.desktop.set_screen(w, h);
        self.desktop.set_pixel_scale(gpu.window.scale_factor() as f32);
        gpu.window.request_redraw();
        if gpu.copied && h264_encoder::available() {
            self.desktop.record_available();
        }
        self.gpu = Some(gpu);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let Some(gpu) = &mut self.gpu else { return };
                gpu.config.width = size.width.max(1);
                gpu.config.height = size.height.max(1);
                gpu.surface.configure(&gpu.device, &gpu.config);
                let (w, h) = App::logical_size(gpu);
                self.desktop.scene.apply_all(demo::resize(w, h));
                self.desktop.set_screen(w, h);
                self.desktop.set_pixel_scale(gpu.window.scale_factor() as f32);
                gpu.window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let Some(gpu) = &self.gpu else { return };
                let scale = gpu.window.scale_factor();
                self.input(Input::MotionTo {
                    x: (position.x / scale) as f32,
                    y: (position.y / scale) as f32,
                });
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let pressed = state == ElementState::Pressed;
                // Control-click is a right-click on a Mac.
                if pressed {
                    self.control_click = cfg!(target_os = "macos") && self.modifiers.control_key();
                }
                if self.control_click {
                    self.control_click = pressed;
                    self.input(Input::Secondary { pressed });
                } else {
                    self.input(Input::Button { pressed });
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Right, .. } => {
                self.input(Input::Secondary { pressed: state == ElementState::Pressed });
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
                let m = self.modifiers;
                self.input(Input::Modifiers(Mods {
                    ctrl: m.control_key(),
                    alt: m.alt_key(),
                    shift: m.shift_key(),
                    logo: m.super_key(),
                }));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                // macOS keeps Cmd+Tab for itself, so the window switcher is Option+Tab here.
                let m = self.modifiers;
                let mods = Mods {
                    ctrl: m.control_key(),
                    alt: m.alt_key(),
                    shift: m.shift_key(),
                    logo: m.super_key(),
                };
                if let Some(media) = winit_media(&event.logical_key) {
                    self.input(Input::Media(media));
                } else if let Some(key) = winit_key(&event.logical_key) {
                    if !event.repeat {
                        let lost = self.keys.press(event.physical_key, key);
                        if let Some(key) = lost {
                            self.input(Input::KeyUp { key });
                        }
                    } else if self.keys.get(&event.physical_key).is_some_and(|k| self.desktop.holds(k)) {
                        // Held for an action: a repeat is nothing, even if Shift changed it.
                        return;
                    } else if self.keys.get(&event.physical_key).is_some_and(|k| k != key) {
                        // Shift changed what it types: the key it was is let go.
                        if let Some(key) = self.keys.press(event.physical_key, key) {
                            self.input(Input::KeyUp { key });
                        }
                    }
                    self.input(Input::Key { key, mods });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(key) = self.keys.release(&event.physical_key) {
                    self.input(Input::KeyUp { key });
                }
            }
            // The keys down now come up in some other window.
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.input(Input::KeysUp);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let Some(gpu) = &self.gpu else { return };
                // Our convention: positive dy moves content up. winit's is the reverse.
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (-x * 48.0, -y * 48.0),
                    MouseScrollDelta::PixelDelta(p) => {
                        let scale = gpu.window.scale_factor();
                        ((-p.x / scale) as f32, (-p.y / scale) as f32)
                    }
                };
                self.input(Input::Scroll { dx, dy });
            }
            // A trackpad pinch (macOS): `delta` is how much it grew since the last.
            WindowEvent::PinchGesture { delta, .. } => {
                self.input(Input::Pinch { scale: (1.0 + delta).max(0.01) as f32 });
            }
            WindowEvent::RedrawRequested => self.redraw(),
            // What was drawn for a recording meanwhile isn't in the window.
            WindowEvent::Occluded(false) => {
                self.desktop.scene.mark_dirty();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Refresh the frame-time readout once a second; this is the only periodic
        // redraw while the desktop is otherwise idle.
        let now = Instant::now();
        if now >= self.next_hud {
            let summary = self.timer.summary();
            if self.opts.continuous {
                log::info!("{summary}");
            }
            crate::stats::log_phases(&self.timer, self.opts.continuous);
            self.desktop.scene.apply(demo::hud(&summary));
            self.desktop.set_frame_stats(self.timer.stats());
            if let Some(gpu) = &self.gpu {
                self.desktop.set_gpu_memory(gpu.renderer.gpu_memory());
            }
            self.timer.reset_window();
            self.next_hud = now + Duration::from_secs(1);
            if let Some(gpu) = &self.gpu {
                gpu.window.request_redraw();
            }
        }
        // Coasting scroll views, the window switcher's timeout, the clock.
        let animating = self.desktop.tick(now);
        self.sync_recorder();
        if let Some(r) = &mut self.recorder {
            r.service(now);
        }
        if let Some(b) = &self.bridge {
            b.send(self.desktop.take_outs());
        }
        if (animating || self.desktop.scene.is_dirty())
            && let Some(gpu) = &self.gpu
        {
            gpu.window.request_redraw();
        }
        if !self.opts.continuous {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                self.recorder
                    .as_ref()
                    .and_then(Recorder::next_wake)
                    .into_iter()
                    .fold(self.next_hud.min(self.desktop.next_wake(now)), Instant::min),
            ));
        }
    }
}

/// A texture like the window's, for a frame that only a recording sees.
fn unseen(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unseen frame"),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// winit's key as ours, if it's one the compositor uses.
fn winit_key(key: &Key) -> Option<input::Key> {
    use input::Key as K;
    Some(match key {
        Key::Named(NamedKey::Tab) => K::Tab,
        Key::Named(NamedKey::Enter) => K::Enter,
        Key::Named(NamedKey::Escape) => K::Escape,
        Key::Named(NamedKey::Backspace) => K::Backspace,
        Key::Named(NamedKey::Delete) => K::Delete,
        Key::Named(NamedKey::ArrowLeft) => K::Left,
        Key::Named(NamedKey::ArrowRight) => K::Right,
        Key::Named(NamedKey::ArrowUp) => K::Up,
        Key::Named(NamedKey::ArrowDown) => K::Down,
        Key::Named(NamedKey::Home) => K::Home,
        Key::Named(NamedKey::End) => K::End,
        Key::Named(NamedKey::PageUp) => K::PageUp,
        Key::Named(NamedKey::PageDown) => K::PageDown,
        Key::Named(NamedKey::PrintScreen) => K::PrintScreen,
        Key::Named(NamedKey::Space) => K::Char(' '),
        Key::Character(s) => K::Char(s.chars().next()?),
        _ => return None,
    })
}

/// winit's media key as ours. (macOS keeps its own media keys for the system's
/// Now Playing, so few reach a window there; on Linux they do.)
fn winit_media(key: &Key) -> Option<input::MediaKey> {
    use input::MediaKey as M;
    Some(match key {
        Key::Named(NamedKey::MediaPlayPause | NamedKey::MediaPlay) => M::PlayPause,
        Key::Named(NamedKey::MediaPause) => M::Pause,
        Key::Named(NamedKey::MediaStop) => M::Stop,
        Key::Named(NamedKey::MediaTrackNext) => M::Next,
        Key::Named(NamedKey::MediaTrackPrevious) => M::Previous,
        Key::Named(NamedKey::AudioVolumeUp) => M::VolumeUp,
        Key::Named(NamedKey::AudioVolumeDown) => M::VolumeDown,
        Key::Named(NamedKey::AudioVolumeMute) => M::Mute,
        _ => return None,
    })
}

async fn init_gpu(window: Arc<Window>, event_loop: &ActiveEventLoop) -> Gpu {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(Box::new(
        event_loop.owned_display_handle(),
    )));
    let surface = instance.create_surface(window.clone()).expect("create surface");
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await
        .expect("no compatible GPU adapter");
    log::info!("adapter: {:?}", adapter.get_info());
    let (device, queue) =
        adapter.request_device(&wgpu::DeviceDescriptor::default()).await.expect("request device");

    let caps = surface.get_capabilities(&adapter);
    let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);
    let size = window.inner_size();
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(&device, &config);
    let renderer = Renderer::new(&device, &queue, format);
    let copied = caps.usages.contains(wgpu::TextureUsages::COPY_SRC);
    Gpu { instance, device, queue, surface, config, renderer, copied, window }
}
