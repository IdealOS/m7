use crate::{Cache, Params, Resolution};
use std::{mem, slice};
use wgpu::{BindGroup, Buffer, BufferDescriptor, BufferUsages, Device, Queue};

/// Controls the visible area of all text for a given renderer. Any text outside of the visible
/// area will be clipped.
///
/// Many projects will only ever need a single `Viewport`, but it is possible to create multiple
/// `Viewport`s if you want to render text to specific areas within a window (without having to)
/// bound each `TextArea`).
#[derive(Debug)]
pub struct Viewport {
    params: Params,
    params_buffer: Buffer,
    pub(crate) bind_group: BindGroup,
    /// moxon: the paints' bind group (group 2), for a [`Cache::with_paint`] cache.
    pub(crate) paint: Option<BindGroup>,
}

impl Viewport {
    /// Creates a new `Viewport` with the given `device` and `cache`.
    pub fn new(device: &Device, cache: &Cache) -> Self {
        let params = Params {
            screen_resolution: Resolution {
                width: 0,
                height: 0,
            },
            weight: 0.0,
            _pad: 0,
        };

        let params_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("glyphon params"),
            size: mem::size_of::<Params>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = cache.create_uniforms_bind_group(device, &params_buffer);

        Self {
            params,
            params_buffer,
            bind_group,
            paint: None,
        }
    }

    /// moxon: the paints text is drawn with from now on, made by
    /// [`Cache::create_paint_bind_group`]: needed by a [`Cache::with_paint`] cache.
    pub fn set_paint(&mut self, paint: BindGroup) {
        self.paint = Some(paint);
    }

    /// Updates the `Viewport` with the given `resolution`.
    pub fn update(&mut self, queue: &Queue, resolution: Resolution) {
        if self.params.screen_resolution != resolution {
            self.params.screen_resolution = resolution;
            self.write(queue);
        }
    }

    /// moxon: draw dark text heavier, by `weight` from 0 (as it is) to 2: its half-covered
    /// edges are filled out, the more the darker it is.
    pub fn set_weight(&mut self, queue: &Queue, weight: f32) {
        if self.params.weight != weight {
            self.params.weight = weight;
            self.write(queue);
        }
    }

    fn write(&self, queue: &Queue) {
        queue.write_buffer(&self.params_buffer, 0, unsafe {
            slice::from_raw_parts(
                &self.params as *const Params as *const u8,
                mem::size_of::<Params>(),
            )
        });
    }

    /// Returns the current resolution of the `Viewport`.
    pub fn resolution(&self) -> Resolution {
        self.params.screen_resolution
    }
}
