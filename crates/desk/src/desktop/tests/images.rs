//! Images: loading blobs, decoding at the shown size, uploading, cancelling.

use super::*;

#[test]
fn images_load_their_blob_once_and_draw_its_pixels() {
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 3, 2);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200u8; 18]).unwrap();
    }
    let hash = "ab".repeat(32);
    let out = d.call(request(7, "open_window", json!({"title": "Pics"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {}},
        {"op": "create", "id": 3, "type": "image", "props": {"blob": hash}},
        {"op": "create", "id": 4, "type": "image", "props": {"blob": hash}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1}
    ]);
    let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
    let me = Some("org.example.test".to_owned());
    assert_eq!(
        fetches,
        [&Out::FetchBlob { hash: hash.clone(), app: me.clone() }],
        "once for both, as the app"
    );
    assert!(d.draw_list().layers.iter().all(|l| l.images.is_empty()), "a placeholder until it loads");
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(png) });
    let img = global(&d, window, 3);
    assert!(d.prop(img, "_px").is_none(), "still a placeholder while it decodes");
    assert_eq!(prop(&d, img, "_iw"), json!(3), "though laid out at its size, from its header");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(3), json!(2)));
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn.len(), 2);
    assert!(drawn.iter().all(|i| i.pixels.as_ref().is_some_and(|p| p.width == 3)));
    // A bad blob is logged and leaves the placeholder.
    d.call(Call::Blob { hash: "cd".repeat(32), app: me.clone(), result: Ok(b"junk".to_vec()) });
    d.call(Call::Blob { hash: "é".repeat(40), app: me.clone(), result: Err("gone".into()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert!(!d.decoding_images());
    // A name that isn't a hash (here, one a byte-slicing log line would have
    // cut mid-character) is never fetched.
    let ops = json!([
        {"op": "create", "id": 5, "type": "image", "props": {"blob": "é".repeat(40)}},
        {"op": "create", "id": 6, "type": "image", "props": {"blob": "../../etc/passwd"}},
        {"op": "insert", "parent": 2, "child": 5, "index": 2},
        {"op": "insert", "parent": 2, "child": 6, "index": 3}
    ]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
}

#[test]
fn an_image_given_another_blob_loads_and_draws_the_new_one() {
    let mut d = desk();
    let png = |w: u32| {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![50u8; 3 * w as usize]).unwrap();
        out
    };
    let (back, face) = ("ba".repeat(32), "fa".repeat(32));
    let out = d.call(request(7, "open_window", json!({"title": "Cards"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "image", "props": {"blob": back}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    d.call(Call::Blob { hash: back.clone(), app: me.clone(), result: Ok(png(2)) });
    assert!(d.finish_decoding(DECODE_WAIT));
    // Turned face up: the same node shows another blob.
    let ops = json!([{"op": "set", "id": 2, "props": {"blob": face}}]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
    assert_eq!(fetches, [&Out::FetchBlob { hash: face.clone(), app: me.clone() }], "the new blob is fetched");
    d.call(Call::Blob { hash: face.clone(), app: me.clone(), result: Ok(png(5)) });
    assert!(d.finish_decoding(DECODE_WAIT));
    let img = global(&d, window, 2);
    assert_eq!(prop(&d, img, "_iw"), json!(5), "laid out at the new picture's size");
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].blob, face);
    assert!(drawn[0].pixels.as_ref().is_some_and(|p| p.width == 5), "drawing the new pixels");
    // Back again: already loaded, so nothing to fetch.
    let ops = json!([{"op": "set", "id": 2, "props": {"blob": back}}]);
    let out = d.call(request(10, "commit", json!({"window": window, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(prop(&d, img, "_iw"), json!(2));
}

#[test]
fn an_apps_images_show_only_once_it_may_read_them() {
    let mut d = desk();
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[9u8; 3]).unwrap();
    }
    let hash = "ef".repeat(32);
    let image = json!([{"op": "create", "id": 2, "type": "image", "props": {"blob": hash}}, {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
    let a = open(&mut d, 10, image.clone());
    d.call(Call::Blob { hash: hash.clone(), app: Some("org.example.test".into()), result: Ok(png.clone()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1));
    // Another app showing the same blob is checked on its own: the cached
    // pixels aren't shown until db says it may read it.
    let other = Some(Sender::App { app: "org.example.other".into(), conn: 4 });
    let out = d.call(Call::Request {
        id: 20,
        from: other.clone(),
        method: "open_window".into(),
        params: json!({"title": "B"}),
        stream: true,
    });
    let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
    let b = data["window"].as_u64().unwrap();
    let out = d.call(Call::Request {
        id: 21,
        from: other,
        method: "commit".into(),
        params: json!({"window": b, "ops": image}),
        stream: false,
    });
    assert!(
        out.contains(&Out::FetchBlob { hash: hash.clone(), app: Some("org.example.other".into()) }),
        "{out:?}"
    );
    assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "nothing shown yet");
    d.call(Call::Blob {
        hash: hash.clone(),
        app: Some("org.example.other".into()),
        result: Err("permission_denied".into()),
    });
    assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "denied: still nothing");
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1), "the first app's stays");
    // When the first app's grants change, its image is checked again.
    grant(
        &mut d,
        3,
        json!([{"id": 1, "app": "org.example.test", "capability": "network", "granted": 0, "by": "t"}]),
    );
    assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(0));
}

/// Long enough for a worker to decode a few small PNGs on a loaded machine.
const DECODE_WAIT: Duration = Duration::from_secs(20);

/// A grey PNG `w` by `h`.
fn grey_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&vec![99; (w * h) as usize]).unwrap();
    out
}

/// A window of `n` image nodes (ids 10 on), each its own blob, and the blobs.
fn image_grid(d: &mut Desktop, request_id: u64, n: usize) -> (u64, Vec<String>) {
    let hashes: Vec<String> = (0..n).map(|i| format!("{request_id:032x}{:032x}", i + 1)).collect();
    let mut ops = vec![json!({"op": "create", "id": 2, "type": "grid", "props": {"columns": 8}})];
    ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
    for (i, hash) in hashes.iter().enumerate() {
        let id = 10 + i as u64;
        ops.push(
            json!({"op": "create", "id": id, "type": "image", "props": {"blob": hash, "w": 40, "h": 40}}),
        );
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    (open(d, request_id, Value::Array(ops)), hashes)
}

/// Start decoding what's arrived, as the next frame would, and wait for it
/// all, without showing any of it.
fn decode_all(d: &mut Desktop) {
    d.relayout();
    d.start_arrived();
    assert!(d.decodes.wait(DECODE_WAIT));
}

/// How many of the window's image nodes show their pixels.
fn images_shown(d: &mut Desktop) -> usize {
    d.draw_list().layers.iter().flat_map(|l| &l.images).filter(|i| i.pixels.is_some()).count()
}

#[test]
fn images_decode_off_the_frame_loop_and_show_placeholders_until_then() {
    let mut d = desk();
    let (w, hashes) = image_grid(&mut d, 30, 3);
    let me = Some("org.example.test".to_owned());
    let placeholders = |d: &mut Desktop| {
        let list = d.draw_list();
        let quads =
            list.layers.iter().flat_map(|l| &l.quads).filter(|q| q.rect.w == 40.0 && q.rect.h == 40.0);
        quads.count()
    };
    assert_eq!(placeholders(&mut d), 3, "grey boxes until the blobs come");
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(40, 40)) });
    }
    // Arriving decodes nothing here: the tiles are still boxes, however long
    // the workers take, until a frame picks the pixels up.
    assert!(d.decoding_images());
    assert_eq!(images_shown(&mut d), 0);
    assert_eq!(placeholders(&mut d), 3);
    let now = Instant::now();
    assert!(d.next_wake(now) <= now + Duration::from_millis(16), "frames come while images decode");
    decode_all(&mut d);
    assert_eq!(images_shown(&mut d), 0, "decoded, but not until the next frame");
    d.tick(Instant::now());
    assert_eq!(images_shown(&mut d), 3);
    assert_eq!(placeholders(&mut d), 0);
    assert_eq!(prop(&d, global(&d, w, 10), "_iw"), json!(40));
    assert!(!d.decoding_images());
    // (Once the window has finished opening.)
    let later = Instant::now() + Duration::from_secs(5);
    d.tick(later);
    assert!(d.next_wake(later) > later + Duration::from_millis(16), "and no more frames for them");
    // Shown again, they come from the cache, at once.
    let ops = json!([
        {"op": "create", "id": 50, "type": "image", "props": {"blob": hashes[0]}},
        {"op": "insert", "parent": 2, "child": 50, "index": 3}
    ]);
    let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(prop(&d, global(&d, w, 50), "_iw"), json!(40));
    assert!(!d.decoding_images());
}

#[test]
fn a_frame_uploads_only_a_few_new_images() {
    let mut d = desk();
    // 256x256 is 256 KB of pixels: four fit in a megabyte.
    d.set_upload_budget(1024 * 1024, 16);
    let (_, hashes) = image_grid(&mut d, 30, 18);
    let me = Some("org.example.test".to_owned());
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    decode_all(&mut d);
    let mut shown = Vec::new();
    while d.decoding_images() {
        d.tick(Instant::now());
        shown.push(images_shown(&mut d));
    }
    assert_eq!(shown, [4, 8, 12, 16, 18], "four a frame");
}

#[test]
fn big_pictures_wait_until_uploaded_a_strip_at_a_time() {
    let mut d = desk();
    // 256x256 is 256 KB: bigger than 200 KB goes up in strips first.
    d.set_strip_uploads(Some(200 * 1024));
    let (_, hashes) = image_grid(&mut d, 30, 2);
    let me = Some("org.example.test".to_owned());
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    decode_all(&mut d);
    d.tick(Instant::now());
    assert_eq!(images_shown(&mut d), 0, "decoded, held until uploaded");
    let held: Vec<String> = d.held_uploads().into_iter().map(|(h, _)| h).collect();
    assert_eq!(held.len(), 2);
    assert!(d.decoding_images(), "frames keep coming meanwhile");
    d.uploaded(&held[..1]);
    assert_eq!(images_shown(&mut d), 1);
    assert_eq!(d.held_uploads().len(), 1);
    d.uploaded(&held[1..]);
    assert_eq!(images_shown(&mut d), 2);
    assert!(!d.decoding_images());

    // Small pictures show as soon as they're decoded.
    let mut d = desk();
    d.set_strip_uploads(Some(300 * 1024));
    let (_, hashes) = image_grid(&mut d, 30, 2);
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    decode_all(&mut d);
    d.tick(Instant::now());
    assert_eq!(images_shown(&mut d), 2);
    assert!(d.held_uploads().is_empty());
}

#[test]
fn turning_strip_uploads_off_shows_what_was_held() {
    let mut d = desk();
    d.set_strip_uploads(Some(1024));
    let (_, hashes) = image_grid(&mut d, 30, 1);
    let me = Some("org.example.test".to_owned());
    d.call(Call::Blob { hash: hashes[0].clone(), app: me, result: Ok(grey_png(256, 256)) });
    decode_all(&mut d);
    d.tick(Instant::now());
    assert_eq!(images_shown(&mut d), 0);
    d.set_strip_uploads(None);
    assert_eq!(images_shown(&mut d), 1);
}

/// A 32x16 JPEG, red on the left and blue on the right.
const COLOR_JPEG: &[u8] = include_bytes!("../../../../ui/testdata/color.jpg");

/// A window with image nodes (ids 10 on) of `sizes`, each with `fit`, all
/// showing one blob; returns the window, the blob, and the fetch answered.
fn same_blob_at(d: &mut Desktop, sizes: &[(u32, u32)], fit: &str) -> (u64, String) {
    let hash = "4a".repeat(32);
    let mut ops = vec![json!({"op": "create", "id": 2, "type": "vstack", "props": {}})];
    ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
    for (i, (w, h)) in sizes.iter().enumerate() {
        let id = 10 + i as u64;
        let props = json!({"blob": hash, "w": w, "h": h, "fit": fit});
        ops.push(json!({"op": "create", "id": id, "type": "image", "props": props}));
        ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
    }
    let w = open(d, 40, Value::Array(ops));
    let me = Some("org.example.test".to_owned());
    d.call(Call::Blob { hash: hash.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
    (w, hash)
}

/// The size of the pixels the desktop holds for `hash`.
fn decoded_size(d: &Desktop, hash: &str) -> Option<(u32, u32)> {
    d.images.get(hash)?.image.as_ref().map(|i| (i.width, i.height))
}

#[test]
fn images_decode_at_the_size_they_are_shown() {
    let mut d = desk();
    // Shown 4x2, the 32x16 JPEG decodes at an eighth; laid out at its own
    // size from its header first, though its node gives a box.
    let (w, hash) = same_blob_at(&mut d, &[(4, 2)], "fill");
    let img = global(&d, w, 10);
    assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(32), json!(16)));
    assert!(prop(&d, img, "_px").is_null());
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((4, 2)));
    assert_eq!(prop(&d, img, "_px"), json!(true));
    assert_eq!(prop(&d, img, "_iw"), json!(32), "still its own size, not the decoded one");

    // Grown, it's fetched again and decoded bigger; the small one shows
    // meanwhile.
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 16, "h": 8}}]);
    let out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
    assert_eq!(images_shown(&mut d), 1, "the small pixels, stretched, until then");
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    let list = d.draw_list();
    let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
    assert_eq!(drawn[0].pixels.as_ref().map(|p| p.width), Some(16), "drawn with the new pixels");

    // Shrunk again, it keeps the bigger pixels (no decoding back and forth).
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 4, "h": 2}}]);
    let out = d.call(request(42, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    // Shown whole, it decodes whole, and that's as big as it gets.
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 64, "h": 32}}]);
    d.call(request(43, "commit", json!({"window": w, "ops": ops}), false));
    d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
    let ops = json!([{"op": "set", "id": 10, "props": {"w": 128, "h": 64}}]);
    let out = d.call(request(44, "commit", json!({"window": w, "ops": ops}), false));
    assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "already whole: {out:?}");
}

/// An html page's pictures too: at the size its attributes or style give, or no
/// wider than the page for one that sizes its own box, and bigger as they're shown
/// bigger.
#[test]
fn an_html_pages_pictures_decode_at_the_size_they_are_shown() {
    let mut d = desk();
    let me = Some("org.example.test".to_owned());
    let (small, styled, loose) = ("1a".repeat(32), "2a".repeat(32), "3a".repeat(32));
    let page = |w: u32| {
        serde_json::to_value(simplehtml::normalize(&format!(
            r#"<body style="margin:0"><img src="cid:small" width="{w}" height="{}">
            <img src="cid:styled" style="width:8px"><img src="cid:loose"></body>"#,
            w / 2
        )))
        .unwrap()
    };
    let images = json!({"small": small, "styled": styled, "loose": loose});
    let w = open(
        &mut d,
        1,
        json!([
            {"op": "create", "id": 2, "type": "html", "props": {"doc": page(4), "images": images}},
            {"op": "create", "id": 3, "type": "scroll", "props": {"h": 200}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
        ]),
    );
    d.relayout();
    for hash in [&small, &styled, &loose] {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
    }
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &small), Some((4, 2)));
    assert_eq!(decoded_size(&d, &styled), Some((8, 4)), "laid out by its own shape before it's decoded");
    assert_eq!(decoded_size(&d, &loose), Some((32, 16)), "shown at its own size");
    d.relayout();
    let drawn = |d: &mut Desktop, hash: &str| {
        let list = d.draw_list();
        let i = list.layers.iter().flat_map(|l| &l.images).find(|i| i.blob == hash).cloned().unwrap();
        (i.rect.w, i.rect.h)
    };
    assert_eq!(drawn(&mut d, &small), (4.0, 2.0));
    assert_eq!(drawn(&mut d, &styled), (8.0, 4.0), "laid out by its own shape");
    assert!(!d.take_outs().iter().any(|o| matches!(o, Out::FetchBlob { .. })), "nothing to grow");

    // Shown bigger, it's fetched again and decoded bigger.
    let ops = json!([{"op": "set", "id": 2, "props": {"doc": page(16)}}]);
    let mut out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
    d.relayout();
    out.extend(d.take_outs());
    let fetched: Vec<&String> = (out.iter())
        .filter_map(|o| if let Out::FetchBlob { hash, .. } = o { Some(hash) } else { None })
        .collect();
    assert_eq!(fetched, [&small]);
    d.call(Call::Blob { hash: small.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &small), Some((16, 8)));
}

#[test]
fn one_blob_shown_at_two_sizes_decodes_once_for_the_bigger() {
    let mut d = desk();
    let (_, hash) = same_blob_at(&mut d, &[(4, 2), (16, 8)], "fill");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
    assert_eq!(images_shown(&mut d), 2);
    d.relayout();
    assert!(!d.take_outs().iter().any(|o| matches!(o, Out::FetchBlob { .. })), "nothing to grow");
    // At a 2x scale both need twice the pixels.
    let mut d2 = desk();
    d2.set_pixel_scale(2.0);
    let (_, hash) = same_blob_at(&mut d2, &[(4, 2), (8, 4)], "fill");
    assert!(d2.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d2, &hash), Some((16, 8)));
}

/// What's on a canvas can be zoomed, so a thumbnail of the same picture beside it
/// doesn't settle for the thumbnail's pixels.
#[test]
fn a_picture_on_a_canvas_decodes_whole_though_a_thumbnail_shows_it_too() {
    let mut d = desk();
    let (w, hash) = same_blob_at(&mut d, &[(4, 2)], "fill");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((4, 2)));
    let ops = json!([
        {"op": "create", "id": 20, "type": "canvas", "props": {"w": 20, "h": 10}},
        {"op": "create", "id": 21, "type": "image", "props": {"blob": hash, "x": 0, "y": 0, "w": 8, "h": 4}},
        {"op": "insert", "parent": 20, "child": 21, "index": 0},
        {"op": "insert", "parent": 2, "child": 20, "index": 1},
    ]);
    let out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
    d.call(Call::Blob { hash: hash.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
}

#[test]
fn cover_crops_to_the_box_and_contain_fits_inside_it() {
    let mut d = desk();
    // The 32x16 picture in 10x10 boxes.
    let (_, hash) = same_blob_at(&mut d, &[(10, 10)], "cover");
    assert!(d.finish_decoding(DECODE_WAIT));
    // Covering a 10x10 box it's drawn 20x10, more than a half (16x8) gives,
    // so it decodes whole.
    assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
    assert_eq!((item.rect.w, item.rect.h), (10.0, 10.0), "the box");
    assert_eq!(item.uv, crate::scene::Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }, "the middle half");

    let mut d = desk();
    let (_, _) = same_blob_at(&mut d, &[(10, 10)], "contain");
    assert!(d.finish_decoding(DECODE_WAIT));
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
    assert_eq!((item.rect.w, item.rect.h), (10.0, 5.0), "all of it, inside the box");
    assert_eq!(item.uv, crate::scene::Rect::UNIT);
}

#[test]
fn a_turned_image_is_laid_out_drawn_and_decoded_turned() {
    let mut d = desk();
    // The 32x16 picture in an 8x16 box: upright, it fits 8x4 in it.
    let (w, hash) = same_blob_at(&mut d, &[(8, 16)], "contain");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((8, 4)));
    // Turned a quarter, it's 16x32: it fills the box, and needs 16x8 upright.
    let ops = json!([{"op": "set", "id": 10, "props": {"turn": 1}}]);
    let out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
    d.call(Call::Blob { hash: hash.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(decoded_size(&d, &hash), Some((16, 8)), "decoded upright");
    let list = d.draw_list();
    let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
    assert_eq!((item.rect.w, item.rect.h, item.turn), (8.0, 16.0, 1), "drawn turned, filling the box");
    assert_eq!(item.uv, crate::scene::Rect::UNIT);
}

#[test]
fn decodes_for_images_gone_are_cancelled() {
    let mut d = desk();
    let (w, hashes) = image_grid(&mut d, 30, 40);
    let me = Some("org.example.test".to_owned());
    for hash in &hashes {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
    }
    // All but the first two go, before (most likely) the workers reach them.
    let ops: Vec<Value> = (12..50).map(|id| json!({"op": "destroy", "id": id})).collect();
    let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
    assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    d.tick(Instant::now());
    assert!(d.decodes.has(&hashes[0]) || d.images.contains_key(&hashes[0]));
    assert!(hashes[2..].iter().all(|h| !d.decodes.has(h)), "cancelled");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert_eq!(images_shown(&mut d), 2);
    // What the workers had finished of the rest is thrown away, not cached.
    std::thread::sleep(Duration::from_millis(100));
    d.tick(Instant::now());
    assert!(!d.decoding_images());
    assert!(hashes[2..].iter().all(|h| !d.images.contains_key(h)), "none of the rest cached");
    // A window closed with its decodes under way leaves nothing behind either.
    let (_, more) = image_grid(&mut d, 33, 5);
    for hash in &more {
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(64, 64)) });
    }
    d.call(Call::Cancel { id: 33 });
    d.tick(Instant::now());
    assert!(!d.decoding_images(), "cancelled with the window");
    assert!(d.finish_decoding(DECODE_WAIT));
    assert!(more.iter().all(|h| !d.images.contains_key(h)));
}

#[test]
fn an_image_that_listens_is_told_when_it_shows_or_fails() {
    let mut d = desk();
    let (good, junk, gone) = ("ab".repeat(32), "cd".repeat(32), "ef".repeat(32));
    let out = d.call(request(7, "open_window", json!({"title": "Pics"}), true));
    let window = match &out[..] {
        [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
        other => panic!("{other:?}"),
    };
    let ops = json!([
        {"op": "create", "id": 2, "type": "vstack", "props": {}},
        {"op": "create", "id": 3, "type": "image", "props": {"blob": good}},
        {"op": "create", "id": 4, "type": "image", "props": {"blob": junk}},
        {"op": "create", "id": 5, "type": "image", "props": {"blob": gone}},
        {"op": "create", "id": 6, "type": "image", "props": {"blob": good}},
        {"op": "insert", "parent": 1, "child": 2, "index": 0},
        {"op": "insert", "parent": 2, "child": 3, "index": 0},
        {"op": "insert", "parent": 2, "child": 4, "index": 1},
        {"op": "insert", "parent": 2, "child": 5, "index": 2},
        {"op": "insert", "parent": 2, "child": 6, "index": 3},
        {"op": "listen", "id": 3, "events": ["state"]},
        {"op": "listen", "id": 4, "events": ["state"]},
        {"op": "listen", "id": 5, "events": ["state"]}
    ]);
    d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
    let me = Some("org.example.test".to_owned());
    let mut out = d.call(Call::Blob { hash: good.clone(), app: me.clone(), result: Ok(grey_png(3, 2)) });
    out.extend(d.call(Call::Blob { hash: junk.clone(), app: me.clone(), result: Ok(b"junk".to_vec()) }));
    out.extend(d.call(Call::Blob { hash: gone.clone(), app: me.clone(), result: Err("gone".into()) }));
    assert!(d.finish_decoding(DECODE_WAIT));
    out.extend(d.take_outs());
    let mut told: Vec<_> =
        events(&out).into_iter().filter(|(_, e, _)| e == "state").map(|(n, _, v)| (n, v)).collect();
    told.sort_by_key(|(n, _)| *n);
    // Node 6 shows the same picture but doesn't listen.
    assert_eq!(told, [(3, json!("shown")), (4, json!("failed")), (5, json!("failed"))]);
    // A new image of a picture already decoded is told at once.
    let ops = json!([
        {"op": "create", "id": 7, "type": "image", "props": {"blob": good}},
        {"op": "insert", "parent": 2, "child": 7, "index": 4},
        {"op": "listen", "id": 7, "events": ["state"]}
    ]);
    let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
    let told: Vec<_> =
        events(&out).into_iter().filter(|(_, e, _)| e == "state").map(|(n, _, v)| (n, v)).collect();
    assert_eq!(told, [(7, json!("shown"))]);
}
