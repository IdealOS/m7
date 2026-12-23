//! A fence for each frame the display may be given before the GPU has drawn it.
//!
//! A flip mustn't show a buffer the GPU is still drawing into. The kernel can hold
//! it back by itself, by the fences the GPU's driver leaves on the buffer, but only
//! those there when it takes the commit. The Pi's Vulkan driver submits from a
//! thread of its own, and a GPU left idle for 50 ms is powered off and takes 13 to 20
//! ms to come back before its fence is on the buffer: a commit made straight after
//! `submit` got there first, and showed the buffer's old picture (#380).
//!
//! So the frame's submission also signals a semaphore, exported as a sync file for
//! the commit (`IN_FENCE_FD`). Exporting waits until the driver has handed the work to
//! the kernel, not until it's drawn.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use ash::{khr, vk};
use wgpu::hal::api::Vulkan;

/// A semaphore a frame's submission signals, exported once for each frame.
pub struct FrameFence {
    device: wgpu::Device,
    semaphore: vk::Semaphore,
    export: khr::external_semaphore_fd::Device,
}

/// Open `adapter`'s device as `desc` says, with what [`FrameFence::new`] needs too.
/// `None` where the driver hasn't got it, or it isn't Vulkan: open it as usual then.
pub fn open_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    // SAFETY: the adapter isn't destroyed through the guard.
    let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
    if !hal.physical_device_capabilities().supports_extension(khr::external_semaphore_fd::NAME) {
        return None;
    }
    // SAFETY: the callback only adds an extension the driver has.
    let open = unsafe {
        hal.open_with_callback(
            desc.required_features,
            &desc.required_limits,
            &desc.memory_hints,
            Some(Box::new(|args| args.extensions.push(khr::external_semaphore_fd::NAME))),
        )
    };
    drop(hal);
    // SAFETY: the device was just opened from this adapter with `desc`'s features and limits.
    let opened = open
        .map_err(|e| e.to_string())
        .and_then(|open| unsafe { adapter.create_device_from_hal(open, desc) }.map_err(|e| e.to_string()));
    opened.inspect_err(|e| log::warn!("gpu: no device with frame fences ({e})")).ok()
}

impl FrameFence {
    /// A fence for the frames of `device`, if it was opened by [`open_device`] and its
    /// driver can export a semaphore as a sync file.
    pub fn new(device: &wgpu::Device) -> Option<FrameFence> {
        // SAFETY: the device isn't destroyed through the guard.
        let hal = unsafe { device.as_hal::<Vulkan>() }?;
        if !hal.enabled_device_extensions().contains(&khr::external_semaphore_fd::NAME) {
            return None;
        }
        let sync_fd = vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD;
        let instance = hal.shared_instance().raw_instance();
        let mut can = vk::ExternalSemaphoreProperties::default();
        // SAFETY: the physical device is this instance's.
        unsafe {
            instance.get_physical_device_external_semaphore_properties(
                hal.raw_physical_device(),
                &vk::PhysicalDeviceExternalSemaphoreInfo::default().handle_type(sync_fd),
                &mut can,
            );
        }
        if !can.external_semaphore_features.contains(vk::ExternalSemaphoreFeatureFlags::EXPORTABLE) {
            return None;
        }
        let mut exported = vk::ExportSemaphoreCreateInfo::default().handle_types(sync_fd);
        let info = vk::SemaphoreCreateInfo::default().push_next(&mut exported);
        // SAFETY: the extension is on, and the driver exports this type.
        let semaphore = unsafe { hal.raw_device().create_semaphore(&info, None) }
            .inspect_err(|e| log::warn!("gpu: no semaphore for frame fences ({e})"))
            .ok()?;
        let export = khr::external_semaphore_fd::Device::new(instance, hal.raw_device());
        drop(hal);
        Some(FrameFence { device: device.clone(), semaphore, export })
    }

    /// Have the next submission to `queue` signal it. [`FrameFence::export`] comes
    /// right after that submission.
    pub fn stage(&self, queue: &wgpu::Queue) {
        // SAFETY: the queue isn't destroyed through the guard.
        if let Some(q) = unsafe { queue.as_hal::<Vulkan>() } {
            q.add_signal_semaphore(self.semaphore, None);
        }
    }

    /// The fence of the submission just made: a sync file, signalled once the GPU has
    /// finished it, or `None` if it already has. After an error the submission is to be
    /// waited for, and this dropped only after that: its semaphore may be signalled
    /// still, so can't be used again.
    pub fn export(&self, queue: &wgpu::Queue) -> Result<Option<OwnedFd>, String> {
        // SAFETY: the queue isn't destroyed through the guard.
        let unused =
            unsafe { queue.as_hal::<Vulkan>() }.is_none_or(|q| q.remove_signal_semaphore(self.semaphore));
        if unused {
            return Err("the frame's submission didn't signal its fence".into());
        }
        let info = vk::SemaphoreGetFdInfoKHR::default()
            .semaphore(self.semaphore)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::SYNC_FD);
        // SAFETY: a submission that signals the semaphore was made, and exporting takes
        // the signal out of it, so the next frame can use it again.
        let fd = unsafe { self.export.get_semaphore_fd(&info) }
            .map_err(|e| format!("export the frame's fence: {e}"))?;
        // -1 stands for a fence already signalled.
        // SAFETY: otherwise the descriptor is new, and ours.
        Ok((fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) }))
    }
}

impl Drop for FrameFence {
    fn drop(&mut self) {
        // SAFETY: every submission that signals it was exported or waited for.
        if let Some(hal) = unsafe { self.device.as_hal::<Vulkan>() } {
            unsafe { hal.raw_device().destroy_semaphore(self.semaphore, None) };
        }
    }
}

/// Wait until `fence` (a sync file) is signalled: for a display that can't take it.
pub fn wait(fence: &OwnedFd) -> Result<(), String> {
    let mut poll = libc::pollfd { fd: fence.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        // SAFETY: one valid pollfd, whose descriptor `fence` keeps open.
        if unsafe { libc::poll(&mut poll, 1, -1) } > 0 {
            // An error is a fence that failed, so is done too.
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(format!("wait for the frame's fence: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::Offscreen;
    use crate::scene::{DrawList, Layer, QuadItem, Rect, Rgba};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn target(size: u32) -> Option<Offscreen> {
        Offscreen::new(size, size, wgpu::TextureFormat::Bgra8UnormSrgb)
            .inspect_err(|_| eprintln!("no GPU adapter: skipped"))
            .ok()
    }

    fn draw(target: &mut Offscreen) {
        target.draw(&DrawList::default(), 1.0, Rgba([10, 20, 30, 255]), None).expect("draws");
    }

    #[test]
    fn every_frame_not_waited_for_has_a_fence_or_is_done() {
        let Some(mut t) = target(256) else { return };
        if !t.fences_frames() {
            eprintln!("skipped: {} can't export fences", t.adapter.name);
            return;
        }
        t.skip_gpu_wait = true;
        // Many more frames than a process may have files open, were one to leak.
        let open = || std::fs::read_dir("/proc/self/fd").map_or(0, Iterator::count);
        let before = open();
        for _ in 0..300 {
            draw(&mut t);
            if let Some(fence) = t.take_fence() {
                wait(&fence).expect("signalled");
            }
            assert!(t.take_fence().is_none(), "one for each frame");
        }
        assert!(t.fences_frames(), "still fencing");
        assert!(open() < before + 100, "fences closed: {before} files before, {} after", open());
    }

    fn fill(rect: Rect, color: Rgba) -> QuadItem {
        QuadItem {
            rect,
            color,
            border_color: color,
            border_width: 0.0,
            radius: 0.0,
            clip: rect,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        }
    }

    /// Whether the GPU has finished all it was given.
    fn idle(t: &Offscreen) -> bool {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        t.queue().on_submitted_work_done(move || flag.store(true, Ordering::Release));
        t.poll();
        done.load(Ordering::Acquire)
    }

    /// The renderer submits each window's buffer by itself before the frame: the
    /// fence is the frame's all the same.
    #[test]
    fn the_fence_is_the_last_submissions() {
        let Some(mut t) = target(2048) else { return };
        if !t.fences_frames() {
            eprintln!("skipped: {} can't export fences", t.adapter.name);
            return;
        }
        t.set_buffered(true);
        t.skip_gpu_wait = true;
        let all = Rect { x: 0.0, y: 0.0, w: 2048.0, h: 2048.0 };
        for colour in 0..5 {
            let color = Rgba([colour * 40, 90, 120, 128]);
            let window = |key| Layer { key: (key, 0), quads: vec![fill(all, color)], ..Layer::default() };
            let list = DrawList { layers: (1..7).map(window).collect(), ..DrawList::default() };
            t.draw(&list, 1.0, Rgba([10, 20, 30, 255]), None).expect("draws");
            if let Some(fence) = t.take_fence() {
                wait(&fence).expect("signalled");
            }
            // wgpu's own fence is signalled along with it, if a little after.
            std::thread::sleep(std::time::Duration::from_millis(1));
            assert!(idle(&t), "still drawing after the fence");
        }
    }

    fn draw_aside(t: &mut Offscreen, view: &wgpu::TextureView, colour: u8, fence: bool) -> bool {
        let all = Rect { x: 0.0, y: 0.0, w: 2048.0, h: 2048.0 };
        let layer = Layer { quads: vec![fill(all, Rgba([colour, 90, 120, 128])); 8], ..Layer::default() };
        let list = DrawList { layers: vec![layer], ..DrawList::default() };
        t.render_aside(view, (2048, 2048), &list, 1.0, Rgba::TRANSPARENT, fence).expect("draws")
    }

    /// A window drawn for its plane and the frame drawn after it: the frame's fence
    /// doesn't take the place of the window's, though that's taken last.
    #[test]
    fn a_window_drawn_aside_has_a_fence_besides_the_frames() {
        let Some(mut t) = target(2048) else { return };
        if !t.fences_frames() {
            eprintln!("skipped: {} can't export fences", t.adapter.name);
            return;
        }
        t.skip_gpu_wait = true;
        let (_texture, view, ..) = t.stand_in();
        for colour in 0..5 {
            assert!(draw_aside(&mut t, &view, colour * 40, true), "left a fence");
            draw(&mut t);
            let fences = [t.take_fence(), t.take_aside_fence().expect("exported")];
            assert!(t.take_aside_fence().unwrap().is_none(), "one for each");
            for fence in fences.iter().flatten() {
                wait(fence).expect("signalled");
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            assert!(idle(&t), "still drawing after the fences");
        }
        // One nobody took doesn't get in the next one's way.
        assert!(draw_aside(&mut t, &view, 10, true));
        assert!(draw_aside(&mut t, &view, 20, true));
        if let Some(fence) = t.take_aside_fence().expect("exported") {
            wait(&fence).expect("signalled");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(idle(&t), "still drawing after the fence");
    }

    #[test]
    fn a_window_drawn_aside_without_a_fence_is_waited_for() {
        let Some(mut t) = target(2048) else { return };
        let (_texture, view, ..) = t.stand_in();
        let waited = |t: &mut Offscreen, fence| {
            assert!(!draw_aside(t, &view, 10, fence), "no fence");
            assert!(idle(t), "the GPU is done with it");
            assert!(t.take_aside_fence().unwrap().is_none());
        };
        // Frames are waited for, so it is; then not allowed one; then none to be had.
        waited(&mut t, true);
        t.skip_gpu_wait = true;
        waited(&mut t, false);
        t.stop_fencing();
        waited(&mut t, true);
    }

    #[test]
    fn a_frame_drawn_without_a_fence_is_waited_for() {
        let Some(mut t) = target(256) else { return };
        t.skip_gpu_wait = true;
        t.stop_fencing();
        assert!(!t.fences_frames());
        draw(&mut t);
        assert!(t.take_fence().is_none());
        assert!(idle(&t), "the GPU is done with it");
    }

    #[test]
    fn waiting_ends_when_the_file_is_ready() {
        let (read, write) = std::io::pipe().unwrap();
        let fence = OwnedFd::from(read);
        let waits = std::thread::spawn(move || wait(&fence));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!waits.is_finished());
        std::io::Write::write_all(&mut { write }, b"x").unwrap();
        waits.join().unwrap().unwrap();
    }
}
