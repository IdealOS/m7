//! What glyphs new to the atlas cost, split into rasterizing them and uploading
//! them: on the Pi, a resize frame that shows an email at a size not drawn
//! before spends 60–115 ms preparing glyphs (`drag-bench --each`), 30 times
//! what the same frame takes on a desktop machine. Run with
//! `cargo run --release -p compositor --bin glyph-bench`, or on the Pi with
//! `tools/pi-bench glyph-bench HOST`.
//!
//! A paragraph of prose is shaped at `--sizes` sizes from 14 px down in steps of
//! 1/32, as an email shown smaller to fit is, and each size's glyphs (one per
//! font, glyph and subpixel position) are timed four ways:
//!
//! - **raster**: swash rasterizing them, on the CPU only;
//! - **upload**: one `write_texture` for each into a 2048x2048 R8 texture (what
//!   glyphon does for each new glyph), then the submit, waited on;
//! - **one upload**: the same pixels in one `write_texture`, to compare;
//! - **prepare**: glyphon preparing the text into a fresh atlas, all of the above.

use std::time::{Duration, Instant};

use compositor::headless::Offscreen;
use glyphon::{
    Attrs, Buffer, Cache, Color, Metrics, Resolution, Shaping, SwashCache, TextArea, TextAtlas, TextBounds,
    TextRenderer, Viewport,
};

const TEXT: &str = "The light over the harbour was thin and grey when she walked down to the boats. \
    Forty-two crates of oranges, $3,150 in all, waited on the quay (marked FRAGILE) beside \
    nets, rope and a bicycle; nobody claimed them until the Thursday after the storm.";

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() {
    let mut sizes = 8usize;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--sizes" => sizes = it.next().and_then(|v| v.parse().ok()).expect("--sizes N"),
            _ => {
                eprintln!("usage: glyph-bench [--sizes N]");
                std::process::exit(2);
            }
        }
    }
    let target = Offscreen::new(800, 600, wgpu::TextureFormat::Bgra8UnormSrgb).expect("a GPU");
    let (device, queue) = (target.device(), target.queue());
    let mut fonts = compositor::fonts::system();
    let mut swash = SwashCache::new();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glyph-bench"),
        size: wgpu::Extent3d { width: 2048, height: 2048, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    println!(
        "size     glyphs   raster ms (µs each)   upload ms (µs each)   one upload ms   prepare ms (µs each)"
    );
    let mut totals = [0.0f64; 4];
    let mut count = 0usize;
    for step in 0..sizes {
        let size = 14.0 * (32 - step) as f32 / 32.0;
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, size * 1.3));
        buffer.set_size(Some(600.0), None);
        buffer.set_text(TEXT, &Attrs::new(), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let mut keys = Vec::new();
        for run in buffer.layout_runs() {
            for g in run.glyphs {
                keys.push(g.physical((0.0, 0.0), 1.0).cache_key);
            }
        }
        keys.sort_by_key(|k| (k.font_id, k.glyph_id, k.x_bin as u8, k.y_bin as u8));
        keys.dedup();

        let started = Instant::now();
        let images: Vec<_> = keys.iter().filter_map(|&k| swash.get_image_uncached(&mut fonts, k)).collect();
        let raster = started.elapsed();

        // As glyphon does: each glyph written where the packer put it.
        let started = Instant::now();
        let (mut x, mut y, mut row) = (0u32, 0u32, 0u32);
        let mut placed = Vec::new();
        for image in &images {
            let (w, h) = (image.placement.width, image.placement.height);
            if w == 0 || h == 0 {
                continue;
            }
            if x + w > 2048 {
                (x, y, row) = (0, y + row, 0);
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &image.data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: None },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            placed.push((w, h));
            (x, row) = (x + w, row.max(h));
        }
        queue.submit([]);
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let upload = started.elapsed();

        // The same pixels as one strip, in one write.
        let width: u32 = placed.iter().map(|p| p.0).sum::<u32>().clamp(1, 2048);
        let height: u32 = placed.iter().map(|p| p.1).max().unwrap_or(1)
            * (placed.iter().map(|p| p.0).sum::<u32>() / 2048 + 1);
        let strip = vec![0u8; (width * height.min(2048)) as usize];
        let started = Instant::now();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &strip,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: None },
            wgpu::Extent3d { width, height: height.min(2048), depth_or_array_layers: 1 },
        );
        queue.submit([]);
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let one = started.elapsed();

        // glyphon, into a fresh atlas so every glyph is new to it.
        let cache = Cache::new(device);
        let mut atlas = TextAtlas::new(device, queue, &cache, wgpu::TextureFormat::Bgra8UnormSrgb);
        let mut viewport = Viewport::new(device, &cache);
        viewport.update(queue, Resolution { width: 800, height: 600 });
        let mut renderer = TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);
        let area = TextArea {
            buffer: &buffer,
            left: 0.0,
            top: 0.0,
            scale: 1.0,
            bounds: TextBounds { left: 0, top: 0, right: 800, bottom: 600 },
            default_color: Color::rgb(0, 0, 0),
            custom_glyphs: &[],
            paint: 0,
        };
        let started = Instant::now();
        renderer
            .prepare(device, queue, &mut fonts, &mut atlas, &viewport, [area], &mut swash)
            .expect("prepare");
        queue.submit([]);
        device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
        let prepare = started.elapsed();

        let n = keys.len().max(1) as f64;
        println!(
            "{size:>5.2}  {:>7}   {:>8.2} ({:>6.1})     {:>8.2} ({:>6.1})     {:>10.2}     {:>8.2} ({:>6.1})",
            keys.len(),
            ms(raster),
            ms(raster) * 1000.0 / n,
            ms(upload),
            ms(upload) * 1000.0 / n,
            ms(one),
            ms(prepare),
            ms(prepare) * 1000.0 / n
        );
        for (t, d) in totals.iter_mut().zip([raster, upload, one, prepare]) {
            *t += ms(d);
        }
        count += keys.len();
    }
    let n = count.max(1) as f64;
    println!(
        "all    {count:>7}   {:>8.2} ({:>6.1})     {:>8.2} ({:>6.1})     {:>10.2}     {:>8.2} ({:>6.1})",
        totals[0],
        totals[0] * 1000.0 / n,
        totals[1],
        totals[1] * 1000.0 / n,
        totals[2],
        totals[3],
        totals[3] * 1000.0 / n
    );
}
