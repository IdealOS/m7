//! Pictures coded as H.264 by the graphics.
//!
//! Each picture is copied into a surface, coded, and waited for, so what comes out is
//! that picture's. The graphics keep what a decoder will have made of it in another
//! surface, which the next picture refers to. The headers are ours: [`crate::headers`].
//!
//! Coding uses the entry point that has the graphics' shaders look for motion
//! (`VAEntrypointEncSlice`). The other, low-power one needs firmware for the bit rate
//! that isn't loaded on the older chips.

use std::ffi::{c_int, c_void};
use std::time::Duration;

use crate::graphics::{Buffers, Graphics};
use crate::headers::{self, Shape};
use crate::sys::encode as e;
use crate::sys::{self, Id, Picture};

/// How long a picture may take before the graphics are taken to have stalled.
const PATIENCE: Duration = Duration::from_secs(2);

/// How to code.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub shape: Shape,
    /// Bits a second, on average.
    pub bitrate: u32,
    /// The most pictures from one keyframe to the next.
    pub keyframe_every: u32,
}

/// The planes to fill with a picture: the luma, then the chroma, each with the bytes from
/// one of its rows to the next.
pub type Planes<'a> = ((&'a mut [u8], usize), (&'a mut [u8], usize));

pub struct Encoder {
    graphics: Graphics,
    settings: Settings,
    config: Id,
    context: Id,
    /// What goes in; and two that hold what decoding gives, the last picture's and the
    /// one before it, which is written over next.
    surfaces: Vec<Id>,
    image: e::Image,
    coded: Id,
    /// Pictures since the last keyframe, which is 0, if there's been one.
    since: Option<u32>,
    keyframes: u16,
    /// Which of the two the next picture's goes in.
    into: usize,
}

/// `VAConfigAttrib`s the graphics must have to code this way.
fn supported(g: &Graphics, profile: c_int) -> Result<(), String> {
    let kinds = [sys::CONFIG_RT_FORMAT, sys::CONFIG_RATE_CONTROL, sys::CONFIG_PACKED_HEADERS];
    let mut asked = kinds.map(|kind| sys::ConfigAttrib { kind, value: sys::CONFIG_NOT_SUPPORTED });
    // SAFETY: a display that's started, and as many attributes as it's told.
    let status = unsafe {
        (g.lib.config_attributes)(
            g.display,
            profile,
            sys::ENTRYPOINT_ENCODE,
            asked.as_mut_ptr(),
            asked.len() as c_int,
        )
    };
    g.check(status, "the graphics don't code H.264")?;
    let needed = [sys::RT_FORMAT_YUV420, sys::RATE_VARIABLE, sys::PACKED_SEQUENCE | sys::PACKED_SLICE];
    for ((a, needed), what) in
        asked.iter().zip(needed).zip(["from NV12", "to a bit rate", "with our headers"])
    {
        if a.value == sys::CONFIG_NOT_SUPPORTED || a.value & needed != needed {
            return Err(format!("the graphics don't code H.264 {what} ({:#x})", a.value));
        }
    }
    Ok(())
}

impl Encoder {
    pub fn open(settings: Settings) -> Result<Encoder, String> {
        Encoder::with(Graphics::open()?, settings)
    }

    fn with(graphics: Graphics, settings: Settings) -> Result<Encoder, String> {
        let shape = settings.shape;
        let profile = if shape.high { sys::PROFILE_H264_HIGH } else { sys::PROFILE_H264_MAIN };
        supported(&graphics, profile)?;
        let mut enc = Encoder {
            graphics,
            settings,
            config: sys::INVALID_ID,
            context: sys::INVALID_ID,
            surfaces: Vec::new(),
            image: e::Image { id: sys::INVALID_ID, ..Default::default() },
            coded: sys::INVALID_ID,
            since: None,
            keyframes: 0,
            into: 0,
        };
        // What it has made so far is let go of if this fails.
        enc.set_up(profile)?;
        log::info!("coding H.264 with {}", enc.graphics.vendor());
        Ok(enc)
    }

    fn set_up(&mut self, profile: c_int) -> Result<(), String> {
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        let (bw, bh) = self.settings.shape.blocks();
        let (width, height) = (bw * 16, bh * 16);
        let mut asked = [
            (sys::CONFIG_RT_FORMAT, sys::RT_FORMAT_YUV420),
            (sys::CONFIG_RATE_CONTROL, sys::RATE_VARIABLE),
            (sys::CONFIG_PACKED_HEADERS, sys::PACKED_SEQUENCE | sys::PACKED_SLICE),
        ]
        .map(|(kind, value)| sys::ConfigAttrib { kind, value });
        // SAFETY: a display that's started, attributes as counted, and a place for the answer.
        let made = unsafe {
            (lib.create_config)(
                display,
                profile,
                sys::ENTRYPOINT_ENCODE,
                asked.as_mut_ptr().cast(),
                asked.len() as c_int,
                &mut self.config,
            )
        };
        self.graphics.check(made, "an encoder's settings")?;

        let mut pixels = sys::SurfaceAttrib {
            kind: sys::ATTRIB_PIXEL_FORMAT,
            flags: sys::ATTRIB_SETTABLE,
            value_kind: sys::VALUE_INTEGER,
            value: sys::FOURCC_NV12 as usize,
        };
        let mut surfaces = vec![sys::INVALID_ID; 3];
        // SAFETY: room for three surfaces, and one attribute.
        let made = unsafe {
            (lib.create_surfaces)(
                display,
                sys::RT_FORMAT_YUV420,
                width,
                height,
                surfaces.as_mut_ptr(),
                3,
                &mut pixels,
                1,
            )
        };
        self.graphics.check(made, "an encoder's pictures")?;
        self.surfaces = surfaces;

        // SAFETY: the config and surfaces are this display's.
        let made = unsafe {
            (lib.create_context)(
                display,
                self.config,
                width as c_int,
                height as c_int,
                sys::PROGRESSIVE,
                self.surfaces.as_mut_ptr(),
                self.surfaces.len() as c_int,
                &mut self.context,
            )
        };
        self.graphics.check(made, "an encoder")?;

        let mut format = e::ImageFormat {
            fourcc: sys::FOURCC_NV12,
            byte_order: 1, // VA_LSB_FIRST
            bits_per_pixel: 12,
            ..Default::default()
        };
        let mut image = e::Image::default();
        // SAFETY: a format, and a place for the answer.
        let made =
            unsafe { (lib.create_image)(display, &mut format, width as c_int, height as c_int, &mut image) };
        self.graphics.check(made, "memory for a picture")?;
        self.image = image;

        // More than a picture that isn't compressed at all.
        let room = width * height * 3 / 2 + (64 << 10);
        // SAFETY: with no data the driver makes room for this many bytes.
        let made = unsafe {
            (lib.create_buffer)(
                display,
                self.context,
                e::CODED,
                room,
                1,
                std::ptr::null_mut(),
                &mut self.coded,
            )
        };
        self.graphics.check(made, "memory for coded pictures")
    }

    /// Code the picture that `fill` puts in the planes it's given, as a keyframe if
    /// `keyframe`. Gives its access unit, in Annex B, and whether it is one: the first is,
    /// and one at least every [`Settings::keyframe_every`].
    pub fn encode(
        &mut self,
        keyframe: bool,
        fill: impl FnOnce(Planes) -> Result<(), String>,
    ) -> Result<(Vec<u8>, bool), String> {
        self.upload(fill)?;
        let since = match self.since {
            Some(n) if !keyframe && n + 1 < self.settings.keyframe_every => n + 1,
            _ => 0,
        };
        if since == 0 {
            self.keyframes = self.keyframes.wrapping_add(1);
        }
        // If this fails the next starts afresh.
        self.since = None;
        self.submit(since)?;
        let data = self.collect()?;
        self.since = Some(since);
        self.into ^= 1;
        Ok((data, since == 0))
    }

    /// Fill the surface that goes in.
    fn upload(&mut self, fill: impl FnOnce(Planes) -> Result<(), String>) -> Result<(), String> {
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        let shape = self.settings.shape;
        let (bw, bh) = shape.blocks();
        let (width, height) = ((bw * 16) as usize, (bh * 16) as usize);
        let image = self.image;
        let [luma_stride, chroma_stride, _] = image.pitches.map(|p| p as usize);
        let [luma_at, chroma_at, _] = image.offsets.map(|o| o as usize);
        let size = image.data_size as usize;
        if luma_stride < width
            || chroma_stride < width
            || luma_at + luma_stride * height > chroma_at
            || chroma_at + chroma_stride * height / 2 > size
        {
            return Err(format!("the driver laid a picture out strangely: {image:?}"));
        }
        let mut data = std::ptr::null_mut();
        // SAFETY: the image's buffer is this display's.
        self.graphics.check(unsafe { (lib.map)(display, image.buffer, &mut data) }, "a picture's memory")?;
        let filled = if data.is_null() {
            Err("a picture's memory is nowhere".to_string())
        } else {
            // SAFETY: it's mapped, `data_size` bytes of it, until it's unmapped below; and
            // nothing else has it.
            let all = unsafe { std::slice::from_raw_parts_mut(data.cast::<u8>(), size) };
            let (first, second) = all.split_at_mut(chroma_at);
            let luma = &mut first[luma_at..][..luma_stride * height];
            let chroma = &mut second[..chroma_stride * height / 2];
            fill(((&mut *luma, luma_stride), (&mut *chroma, chroma_stride))).map(|()| {
                extend(luma, luma_stride, (shape.width as usize, shape.height as usize), (width, height), 1);
                extend(
                    chroma,
                    chroma_stride,
                    (shape.width as usize, shape.height as usize / 2),
                    (width, height / 2),
                    2,
                );
            })
        };
        // SAFETY: it's mapped, and what was made of the memory is gone.
        self.graphics.check(unsafe { (lib.unmap)(display, image.buffer) }, "a picture's memory")?;
        filled?;
        let (w, h) = (width as u32, height as u32);
        // SAFETY: both are this display's, and that size.
        let put = unsafe { (lib.put_image)(display, self.surfaces[0], image.id, 0, 0, w, h, 0, 0, w, h) };
        self.graphics.check(put, "copying a picture to the graphics")
    }

    /// Have the picture in the first surface coded.
    fn submit(&self, since: u32) -> Result<(), String> {
        let mut buffers = Buffers { graphics: &self.graphics, context: self.context, ids: Vec::new() };
        let shape = self.settings.shape;
        let key = since == 0;
        if key {
            buffers.add(e::SEQUENCE, &mut self.sequence())?;
            let most = self.settings.bitrate / 2 * 3;
            let mut rate = e::Setting {
                kind: e::RATE_CONTROL,
                value: e::RateControl {
                    bits_per_second: most,
                    target_percentage: 67,
                    window: 1000,
                    ..Default::default()
                },
            };
            buffers.add(e::SETTING, &mut rate)?;
            let mut held = e::Setting {
                kind: e::DECODER_BUFFER,
                value: e::DecoderBuffer { fullness: most / 4 * 3, size: most, ..Default::default() },
            };
            buffers.add(e::SETTING, &mut held)?;
            let mut fps = e::Setting {
                kind: e::FRAME_RATE,
                value: e::FrameRate { rate: 1 << 16 | shape.fps, ..Default::default() },
            };
            buffers.add(e::SETTING, &mut fps)?;
        }
        let (mut picture, mut slice) = self.picture(since);
        buffers.add(e::PICTURE, &mut picture)?;
        if key {
            // Both sets go in the one, as the driver takes it as it is.
            let sets = headers::parameter_sets(&shape);
            header(&mut buffers, e::HEADER_SEQUENCE, &sets, sets.len() as u32 * 8)?;
        }
        let (bytes, bits) = headers::slice(since, self.keyframes);
        header(&mut buffers, e::HEADER_SLICE, &bytes, bits)?;
        buffers.add(e::SLICE, &mut slice)?;

        let (lib, display) = (self.graphics.lib, self.graphics.display);
        // SAFETY: the context, surface and buffers are this display's.
        unsafe {
            self.graphics.check((lib.begin)(display, self.context, self.surfaces[0]), "a picture")?;
            let count = buffers.ids.len() as c_int;
            let rendered = (lib.render)(display, self.context, buffers.ids.as_mut_ptr(), count);
            // It's always ended, or the next can't begin.
            let ended = (lib.end)(display, self.context);
            self.graphics.check(rendered, "a picture's parameters")?;
            self.graphics.check(ended, "coding a picture")
        }
    }

    fn sequence(&self) -> e::Sequence {
        let Settings { shape, bitrate, keyframe_every } = self.settings;
        let (w, h) = shape.blocks();
        let (right, bottom) = shape.crop();
        e::Sequence {
            id: 0,
            level: shape.level(),
            intra_period: keyframe_every,
            idr_period: keyframe_every,
            ip_period: 1,
            bits_per_second: bitrate,
            max_refs: 1,
            width_in_blocks: w as u16,
            height_in_blocks: h as u16,
            seq_fields: e::SEQ_420
                | e::SEQ_FRAMES_ONLY
                | e::SEQ_DIRECT_8X8
                | (headers::FRAME_NUM_BITS - 4) << e::SEQ_FRAME_NUM_SHIFT
                | (headers::ORDER_BITS - 4) << e::SEQ_ORDER_SHIFT,
            depth_luma_minus8: 0,
            depth_chroma_minus8: 0,
            cycle_refs: 0,
            cycle: [0; 258],
            cropped: u8::from((right, bottom) != (0, 0)),
            crop: [0, right, 0, bottom],
            vui_present: 1,
            vui_fields: e::VUI,
            aspect_ratio: 0,
            sample_width: 0,
            sample_height: 0,
            units_in_tick: 1,
            time_scale: shape.fps * 2,
            reserved: [0; 4],
        }
    }

    fn picture(&self, since: u32) -> (e::PictureParameters, e::SliceParameters) {
        let shape = self.settings.shape;
        let key = since == 0;
        let of = |surface, since, flags| {
            let order = i32::from(headers::order(since));
            Picture {
                surface,
                frame_idx: headers::frame_num(since).into(),
                flags,
                top_order: order,
                bottom_order: order,
                reserved: [0; 4],
            }
        };
        let mut references = [Picture::NONE; 16];
        let mut lists = [[Picture::NONE; 32]; 2];
        if !key {
            let last = of(self.surfaces[1 + (self.into ^ 1)], since - 1, sys::PICTURE_SHORT_TERM);
            references[0] = last;
            lists[0][0] = last;
        }
        let transform = if shape.high { e::PIC_TRANSFORM_8X8 } else { 0 };
        let picture = e::PictureParameters {
            current: of(self.surfaces[1 + self.into], since, 0),
            references,
            coded: self.coded,
            pps_id: 0,
            sps_id: 0,
            last: 0,
            frame_num: headers::frame_num(since),
            qp: headers::QP,
            num_refs_minus1: [0; 2],
            cb_qp_offset: 0,
            cr_qp_offset: 0,
            pic_fields: if key { e::PIC_IDR } else { 0 }
                | e::PIC_REFERENCE
                | e::PIC_CABAC
                | e::PIC_DEBLOCKING_CONTROL
                | transform,
            reserved: [0; 4],
        };
        let (w, h) = shape.blocks();
        let slice = e::SliceParameters {
            first_block: 0,
            num_blocks: w * h,
            block_info: sys::INVALID_ID,
            kind: if key { 2 } else { 0 },
            pps_id: 0,
            idr_id: if key { self.keyframes } else { 0 },
            order_lsb: headers::order(since),
            order_delta: [0; 3],
            direct_spatial: 0,
            override_refs: 0,
            num_refs_minus1: [0; 2],
            lists,
            log2_denominator_luma: 0,
            log2_denominator_chroma: 0,
            weights: [e::Weights::NONE; 2],
            cabac_init: 0,
            qp_delta: 0,
            deblocking_off: 0,
            alpha_offset_div2: 0,
            beta_offset_div2: 0,
            reserved: [0; 4],
        };
        (picture, slice)
    }

    /// Wait for the picture, and take what it was coded as.
    fn collect(&self) -> Result<Vec<u8>, String> {
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        // SAFETY: the surface is this display's.
        let status = unsafe { (lib.sync)(display, self.surfaces[0], PATIENCE.as_nanos() as u64) };
        if status == sys::TIMED_OUT {
            return Err("the graphics have stalled".into());
        }
        self.graphics.check(status, "the graphics failed on a picture")?;
        let mut segment = std::ptr::null_mut();
        // SAFETY: the buffer is this display's.
        let mapped = unsafe { (lib.map)(display, self.coded, &mut segment) };
        self.graphics.check(mapped, "a coded picture")?;
        let mut data = Vec::new();
        let mut cut = false;
        let mut next: *const c_void = segment;
        while !next.is_null() {
            // SAFETY: a coded buffer's memory is a list of these, valid until it's unmapped.
            let s = unsafe { &*next.cast::<e::Coded>() };
            cut |= s.status & e::CODED_CUT != 0;
            if !s.data.is_null() {
                // SAFETY: as above; it's `size` bytes.
                data.extend_from_slice(unsafe { std::slice::from_raw_parts(s.data, s.size as usize) });
            }
            next = s.next;
        }
        // SAFETY: it's mapped, and nothing refers to it any more.
        self.graphics.check(unsafe { (lib.unmap)(display, self.coded) }, "a coded picture")?;
        if cut || data.is_empty() {
            return Err(format!("the graphics didn't finish a picture ({} bytes)", data.len()));
        }
        Ok(data)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        // SAFETY: each was made on this display, and isn't used again.
        unsafe {
            if self.coded != sys::INVALID_ID {
                (lib.destroy_buffer)(display, self.coded);
            }
            if self.image.id != sys::INVALID_ID {
                (lib.destroy_image)(display, self.image.id);
            }
            if self.context != sys::INVALID_ID {
                (lib.destroy_context)(display, self.context);
            }
            if !self.surfaces.is_empty() {
                (lib.destroy_surfaces)(display, self.surfaces.as_mut_ptr(), self.surfaces.len() as c_int);
            }
            if self.config != sys::INVALID_ID {
                (lib.destroy_config)(display, self.config);
            }
        }
    }
}

/// Give the driver a header of ours.
fn header(buffers: &mut Buffers, kind: u32, bytes: &[u8], bits: u32) -> Result<(), String> {
    buffers.add(e::HEADER, &mut e::Header { kind, bits, hidden: 1, reserved: [0; 4] })?;
    // SAFETY: it's only copied from, whatever C's signature says.
    unsafe { buffers.add_bytes(e::HEADER_DATA, bytes.as_ptr().cast_mut().cast(), bytes.len()) }
}

/// Repeat a plane's last pixel (of `bytes`) and row, from the `w` by `h` that's there to
/// the whole blocks that are coded, where an edge would cost bits. Both widths in bytes.
fn extend(
    plane: &mut [u8],
    stride: usize,
    (w, h): (usize, usize),
    (to_w, to_h): (usize, usize),
    bytes: usize,
) {
    if to_w > w {
        for row in plane.chunks_mut(stride).take(h) {
            for x in w..to_w {
                row[x] = row[x - bytes];
            }
        }
    }
    for y in h..to_h {
        plane.copy_within((h - 1) * stride..(h - 1) * stride + to_w, y * stride);
    }
}

#[cfg(test)]
mod tests;
