//! Images: blobs arriving, decoding, uploading and evicting them.

use super::*;

impl Desktop {
    /// Blob `hash` arrived for `app`: show the pixels if they're cached already
    /// (and big enough), or else read its size from its header, so its image
    /// nodes lay out at it with their placeholders, and decode it next frame
    /// ([`Desktop::take_decoded`]) at the size they're laid out at.
    pub(super) fn blob_loaded(&mut self, hash: String, app: Option<String>, result: Result<Vec<u8>, String>) {
        let asked = self.fetching.remove(&(app.clone(), hash.clone()));
        if self.picture_for_export(&hash, &app, &result) && !asked {
            return; // Only they wanted it.
        }
        // Path data, for path nodes: parsed here, then drawn or refused.
        let paths = self.path_nodes(&hash, &app);
        if !paths.is_empty() {
            match &result {
                Ok(bytes) => {
                    if crate::paths::blob_arrived(&hash, bytes).is_ok() {
                        self.blob_ok.insert((app.clone(), hash.clone()));
                    }
                    paths.iter().for_each(|&id| self.path_arrived(id, &hash));
                }
                Err(e) => {
                    for &id in &paths {
                        self.event(id, "error", json!({"message": format!("path blob: {e}")}));
                    }
                }
            }
            if self.image_nodes(&hash, std::slice::from_ref(&app)).is_empty()
                && !self.scene.ids().any(|id| self.shows_blob(id, &hash))
            {
                return;
            }
        }
        // A failed fetch (db refused this app) never falls back to pixels cached
        // for someone else; a good one reuses them rather than decoding again.
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                log::warn!("image {}: {e}", hash.get(..12).unwrap_or(&hash));
                self.image_failed(&hash, &app);
                // Not for any other failure (db away for a moment, say).
                if app.is_none() && e.starts_with(protocol::db::code::NOT_FOUND) {
                    self.background_missing(&hash);
                }
                return;
            }
        };
        let need = self.image_need(&hash);
        if let Some(c) = self.images.get(&hash)
            && let Some(image) = c.image.clone()
        {
            let covers = c.covers(need);
            let (natural, can_grow) = (c.natural, c.can_grow);
            let ready = crate::decode::Ready {
                hash: hash.clone(),
                image,
                natural,
                can_grow,
                apps: vec![app.clone()],
            };
            self.show_images(vec![ready]);
            if covers {
                return;
            }
        } else {
            let (w, h) = match crate::image::natural_size(&bytes) {
                Ok(size) => size,
                Err(e) => {
                    log::warn!("image {}: {e}", hash.get(..12).unwrap_or(&hash));
                    self.image_failed(&hash, &app);
                    return;
                }
            };
            for id in self.image_nodes(&hash, std::slice::from_ref(&app)) {
                self.set(id, json!({"_iw": w, "_ih": h}));
            }
            self.header_sizes.insert((app.clone(), hash.clone()), (w, h));
            let pages: Vec<NodeId> = (self.scene.ids())
                .filter(|&id| {
                    self.kind(id) == Some(NodeKind::Html)
                        && self.apps.app_of(id) == app.as_deref()
                        && self.shows_blob(id, &hash)
                })
                .collect();
            for id in pages {
                self.size_html_images(id);
            }
        }
        self.arrived.push((hash, app, bytes));
    }

    /// Blob `hash` can't be shown for `app`: tell its image nodes that listen.
    pub(super) fn image_failed(&mut self, hash: &str, app: &Option<String>) {
        for id in self.image_nodes(hash, std::slice::from_ref(app)) {
            if self.apps.listens_for_state(id) {
                self.event(id, "state", json!("failed"));
            }
        }
    }

    /// The image nodes showing blob `hash` for any of `apps`.
    pub(super) fn image_nodes(&self, hash: &str, apps: &[Option<String>]) -> Vec<NodeId> {
        self.scene
            .ids()
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::Image)
                    && self.prop(id, "blob").and_then(Value::as_str) == Some(hash)
                    && apps.iter().any(|a| a.as_deref() == self.apps.app_of(id))
            })
            .collect()
    }

    /// The pixels blob `hash` needs to look sharp in every image node showing it,
    /// as laid out, in screen pixels; `None` if none is laid out yet.
    pub(super) fn image_need(&self, hash: &str) -> Option<(u32, u32)> {
        self.scene
            .ids()
            .filter(|&id| self.shows_blob(id, hash))
            .filter_map(|id| match self.kind(id) {
                Some(NodeKind::Html) => self.html_needs(id)?.get(hash).copied(),
                _ => self.node_need(id),
            })
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    /// The pixels node `id` needs of the blob it shows to look sharp, as laid
    /// out, in screen pixels: `None` for a node not laid out yet, or an html page
    /// (which shows many: see [`Desktop::html_needs`]). One on a canvas isn't laid
    /// out, and can be zoomed or exported at any size, so it needs every pixel.
    fn node_need(&self, id: NodeId) -> Option<(u32, u32)> {
        let kind = self.kind(id)?;
        if kind == NodeKind::Html {
            return None;
        }
        if self.scene.layout_rect(id).is_none() && self.scene.canvas_of(id).is_some() {
            return Some((u32::MAX, u32::MAX));
        }
        let r = self.scene.layout_rect(id).filter(|r| r.w >= 1.0 && r.h >= 1.0)?;
        let s = self.pixel_scale;
        if kind == NodeKind::TextArea {
            // A document's pictures are no wider than it is.
            return Some(((r.w * s).ceil() as u32, (r.w * s).ceil() as u32));
        }
        if kind == NodeKind::Shader {
            // Stretched over the node.
            return Some(((r.w * s).ceil() as u32, (r.h * s).ceil() as u32));
        }
        let p = &self.scene.node(id)?.props;
        // Sized turned, decoded upright.
        let (w, h) = crate::draw::shown_size(
            r.w * s,
            r.h * s,
            crate::draw::turned_size(p, 0.0),
            crate::draw::Fit::of(p),
        );
        Some(if crate::draw::turn(p) % 2 == 1 { (h, w) } else { (w, h) })
    }

    /// The pixels html node `id` needs of each blob in its `images`, as laid out,
    /// in screen pixels: `None` if it isn't laid out yet. A picture that sizes its
    /// own box, whose size isn't known yet, is taken to be as wide as the page; one
    /// the page doesn't show (or hasn't laid out, as while its window is being
    /// resized) needs next to nothing, until it does.
    fn html_needs(&self, id: NodeId) -> Option<HashMap<&str, (u32, u32)>> {
        let laid = self.scene.html_laid(id)?;
        let p = &self.scene.node(id)?.props;
        let s = self.pixel_scale;
        let fixed = self.fixed_pictures.get(&id).map(|(_, f)| f);
        let page = ((laid.width * s).ceil().max(1.0) as u32, 1);
        let mut needs = HashMap::new();
        for (cid, hash) in p.get("images")?.as_object()? {
            let Some(hash) = hash.as_str() else { continue };
            let cid = cid.to_ascii_lowercase();
            let sized =
                crate::html::image_size(p, &cid).is_some() || fixed.is_some_and(|f| f.contains_key(&cid));
            most(&mut needs, hash, if sized { (1, 1) } else { page });
        }
        for item in &laid.items {
            let crate::html::Item::Image { rect, cid, uv, .. } = item else { continue };
            let Some(hash) = crate::html::image_hash(p, cid) else { continue };
            // All of the picture, where only a part is drawn over the box.
            let all = |side: f32, part: f32| (side * s / part.max(0.001)).ceil().max(1.0) as u32;
            most(&mut needs, hash, (all(rect.w, uv.w), all(rect.h, uv.h)));
        }
        Some(needs)
    }

    /// Image nodes laid out bigger than their pixels look sharp at, where the
    /// blob could decode bigger (a JPEG decoded scaled down): fetch it again,
    /// to decode at the new size. The smaller pixels show meanwhile. A blob is
    /// only ever decoded again bigger, never smaller, so one shown at two sizes
    /// keeps the bigger.
    ///
    /// This runs after every layout pass, a window being resized's every frame,
    /// so it goes over the scene once for all the blobs that could grow, not once
    /// for each (which, with a library of thumbnails open, was most of a frame).
    pub(super) fn size_images(&mut self) {
        let growable: HashSet<&str> = self
            .images
            .iter()
            .filter(|(_, c)| c.can_grow && c.image.is_some())
            .map(|(hash, _)| hash.as_str())
            .filter(|hash| {
                !self.decodes.has(hash)
                    && !self.arrived.iter().any(|a| a.0 == *hash)
                    && !self.held.iter().any(|r| r.hash == *hash)
            })
            .collect();
        if growable.is_empty() {
            return;
        }
        // Each growable blob's need, and the first node showing it as an app
        // that may read it, which it's fetched as.
        let mut needs: HashMap<&str, ((u32, u32), Option<NodeId>)> = HashMap::new();
        for id in self.scene.ids() {
            let mut blobs = self.blobs_of(id).filter(|h| growable.contains(h)).peekable();
            if blobs.peek().is_none() {
                continue;
            }
            let html = if self.kind(id) == Some(NodeKind::Html) { self.html_needs(id) } else { None };
            let node = self.node_need(id);
            for hash in blobs {
                let entry = needs.entry(hash).or_insert(((0, 0), None));
                if let Some((w, h)) = html.as_ref().and_then(|n| n.get(hash).copied()).or(node) {
                    entry.0 = (entry.0.0.max(w), entry.0.1.max(h));
                }
                if entry.1.is_none()
                    && self.blob_ok.contains(&(self.apps.app_of(id).map(str::to_owned), hash.to_owned()))
                {
                    entry.1 = Some(id);
                }
            }
        }
        let grow: Vec<(String, Option<String>)> = needs
            .into_iter()
            .filter(|(hash, (need, _))| {
                let need = (need.0 > 0 && need.1 > 0).then_some(*need);
                !self.images[*hash].covers(need)
            })
            .filter_map(|(hash, (_, node))| {
                Some((hash.to_owned(), self.apps.app_of(node?).map(str::to_owned)))
            })
            .collect();
        for (hash, app) in grow {
            if self.fetching.insert((app.clone(), hash.clone())) {
                self.outbox.push(Out::FetchBlob { hash, app });
            }
        }
    }

    /// Start decoding the blobs that arrived, each for the size its image nodes
    /// are laid out at now (unless none shows it any more).
    pub(super) fn start_arrived(&mut self) {
        if self.arrived.is_empty() {
            return;
        }
        // As the pages they're in are laid out now their sizes are known.
        self.relayout();
        let shown = self.image_blobs();
        for (hash, app, bytes) in std::mem::take(&mut self.arrived) {
            if shown.contains(&hash) {
                let need = self.image_need(&hash);
                self.decodes.start(&hash, app, bytes, need);
            }
        }
    }

    /// Show what the decoding workers have finished, as much as one frame should
    /// upload ([`Desktop::set_upload_budget`]); cancel the decodes of blobs no
    /// image node shows any more.
    pub(super) fn take_decoded(&mut self) {
        if !self.decoding_images() {
            return;
        }
        self.start_arrived();
        self.decodes.poll();
        let shown = self.image_blobs();
        self.decodes.retain(|hash| shown.contains(hash));
        self.header_sizes.retain(|(_, hash), _| shown.contains(hash));
        self.held.retain(|r| shown.contains(&r.hash));
        let ready = self.decodes.take(self.upload_budget.0, self.upload_budget.1);
        let ready = self.hold_big(ready);
        self.show_images(ready);
        self.tell_failed();
    }

    /// Keep back the pictures too big to upload in one frame, when the backend
    /// uploads those a strip at a time ([`Desktop::set_strip_uploads`]); the rest
    /// are shown now.
    fn hold_big(&mut self, ready: Vec<crate::decode::Ready>) -> Vec<crate::decode::Ready> {
        let Some(most) = self.strip_uploads else { return ready };
        let (big, small): (Vec<_>, Vec<_>) = ready.into_iter().partition(|r| r.image.rgba.len() > most);
        for r in big {
            // Decoded again (bigger): the new pixels replace the ones on their way.
            self.held.retain(|h| h.hash != r.hash);
            self.held.push(r);
        }
        small
    }

    /// Upload pictures bigger than `bytes` a strip at a time over several frames
    /// before showing them, or (`None`) show each as soon as it's decoded, uploaded
    /// whole as it's first drawn. The KMS backend turns this on (#373): a 12 MP
    /// photo uploaded whole holds up the GPU, so every frame, for ~240 ms on a Pi 4.
    pub fn set_strip_uploads(&mut self, bytes: Option<usize>) {
        self.strip_uploads = bytes;
        if bytes.is_none() {
            let held = std::mem::take(&mut self.held);
            self.show_images(held);
        }
    }

    /// The pictures decoded but held back until uploaded
    /// ([`Desktop::set_strip_uploads`]), oldest first: hand them to
    /// [`crate::headless::Offscreen::upload_ahead`], then what it finished to
    /// [`Desktop::uploaded`].
    pub fn held_uploads(&self) -> Vec<(String, std::sync::Arc<crate::image::Image>)> {
        self.held.iter().map(|r| (r.hash.clone(), r.image.clone())).collect()
    }

    /// Show the held pictures `hashes` names, now uploaded.
    pub fn uploaded(&mut self, hashes: &[String]) {
        if hashes.is_empty() {
            return;
        }
        let (done, held): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.held).into_iter().partition(|r| hashes.contains(&r.hash));
        self.held = held;
        self.show_images(done);
    }

    /// Tell image nodes whose blobs couldn't be decoded.
    fn tell_failed(&mut self) {
        for (hash, apps) in self.decodes.take_failed() {
            for app in apps {
                self.image_failed(&hash, &app);
            }
        }
    }

    /// Decode images on `n` worker threads rather than the default for this
    /// machine's cores. Only before the first image is decoded (the workers start
    /// then); returns whether it took.
    pub fn set_decode_threads(&mut self, n: usize) -> bool {
        self.decodes.set_threads(n)
    }

    /// Show at most `bytes` of newly decoded pixels a frame (always at least one
    /// image), and at most `count` images: what the renderer uploads in a frame.
    pub fn set_upload_budget(&mut self, bytes: usize, count: usize) {
        self.upload_budget = (bytes, count.max(1));
    }

    /// Bytes of decoded pixels the image cache holds (surfaces' frames, kept in
    /// dma-bufs, aren't counted).
    pub fn decoded_image_bytes(&self) -> usize {
        self.images.values().filter_map(|c| c.image.as_ref()).map(|i| i.rgba.len()).sum()
    }

    /// Whether images are still being decoded or waiting to be shown.
    pub fn decoding_images(&self) -> bool {
        self.decodes.busy() || !self.arrived.is_empty() || !self.held.is_empty()
    }

    /// Wait up to `timeout` for every image being decoded, and show them all at
    /// once, for tools and tests that want a settled screen. Returns whether
    /// they all finished.
    pub fn finish_decoding(&mut self, timeout: Duration) -> bool {
        self.relayout();
        self.start_arrived();
        let done = self.decodes.wait(timeout);
        let shown = self.image_blobs();
        self.decodes.retain(|hash| shown.contains(hash));
        self.header_sizes.retain(|(_, hash), _| shown.contains(hash));
        let mut ready = std::mem::take(&mut self.held);
        ready.extend(self.decodes.take_all());
        self.show_images(ready);
        self.tell_failed();
        done
    }

    /// The blobs image nodes name.
    pub(super) fn image_blobs(&self) -> std::collections::HashSet<String> {
        self.scene.ids().flat_map(|id| self.blobs_of(id).map(str::to_owned).collect::<Vec<_>>()).collect()
    }

    /// Cache decoded images, and show them in every image node showing each, of
    /// the apps it was fetched for.
    pub(super) fn show_images(&mut self, ready: Vec<crate::decode::Ready>) {
        if ready.is_empty() {
            return;
        }
        let mut by_hash = HashMap::new();
        for r in ready {
            self.uses += 1;
            for app in &r.apps {
                self.blob_ok.insert((app.clone(), r.hash.clone()));
            }
            for app in &r.apps {
                self.header_sizes.remove(&(app.clone(), r.hash.clone()));
            }
            by_hash.insert(r.hash.clone(), (r.natural, r.apps));
            let cached = Cached {
                image: Some(r.image),
                shared: None,
                used: self.uses,
                natural: r.natural,
                can_grow: r.can_grow,
                idle_since: None,
            };
            // Decoded again bigger: drawn again with the new pixels, though no
            // node changed.
            if self.images.insert(r.hash, cached).is_some() {
                self.scene.mark_dirty();
            }
        }
        let nodes: Vec<(NodeId, (u32, u32))> = self
            .scene
            .ids()
            .filter(|&id| self.kind(id) == Some(NodeKind::Image))
            .filter_map(|id| {
                let (size, apps) = by_hash.get(self.prop(id, "blob").and_then(Value::as_str)?)?;
                let app = self.apps.app_of(id);
                apps.iter().any(|a| a.as_deref() == app).then_some((id, *size))
            })
            .collect();
        for (id, (w, h)) in nodes {
            let first = self.prop(id, "_px").and_then(Value::as_bool) != Some(true);
            self.set(id, json!({"_iw": w, "_ih": h, "_px": true}));
            if first && self.apps.listens_for_state(id) {
                self.event(id, "state", json!("shown"));
            }
        }
        let pages: Vec<NodeId> = self
            .scene
            .ids()
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::Html) && self.blobs_of(id).any(|b| by_hash.contains_key(b))
            })
            .collect();
        for id in pages {
            self.size_html_images(id);
        }
        let documents: Vec<NodeId> = (self.scene.ids())
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::TextArea)
                    && self.blobs_of(id).any(|b| by_hash.contains_key(b))
            })
            .collect();
        for id in documents {
            self.show_document(id);
        }
        // Shader nodes take their pictures as they're drawn.
        if self.scene.ids().any(|id| self.kind(id) == Some(NodeKind::Shader)) {
            self.scene.mark_dirty();
        }
        self.evict_images();
    }

    /// The images in use: those nodes name, and surfaces' frames, shown though
    /// no image node names them.
    fn shown_images(&self) -> std::collections::HashSet<String> {
        self.image_blobs().into_iter().chain(self.surfaces.values().filter_map(|v| v.key.clone())).collect()
    }

    /// Drop the decoded images no node has shown for [`IDLE_IMAGE_KEEP`]: a
    /// closed window's pictures, which otherwise stay until newer ones push
    /// them out ([`Desktop::evict_images`]), and with them the memory, which
    /// goes back to the system. Looked for every [`IDLE_IMAGE_SWEEP`] at most,
    /// from [`Desktop::tick`]. Returns whether any were dropped.
    pub(super) fn expire_idle_images(&mut self, now: Instant) -> bool {
        if self.images_swept.is_some_and(|(at, _)| now.saturating_duration_since(at) < IDLE_IMAGE_SWEEP) {
            return false;
        }
        let shown = self.shown_images();
        let (mut waiting, mut dropped) = (false, false);
        self.images.retain(|hash, c| {
            // A surface's frame is its surface's to drop.
            if shown.contains(hash) || c.image.is_none() || c.shared.is_some() {
                c.idle_since = None;
                return true;
            }
            let since = *c.idle_since.get_or_insert(now);
            if now.saturating_duration_since(since) < IDLE_IMAGE_KEEP {
                waiting = true;
                return true;
            }
            dropped = true;
            false
        });
        self.images_swept = Some((now, waiting));
        if dropped {
            let images = &self.images;
            self.blob_ok.retain(|(_, h)| images.contains_key(h));
            // A tinted copy (a mask's) holds the picture it was made from:
            // it goes with it, or the picture's pixels would stay.
            self.tinted.retain(|name, _| {
                crate::image::tint_of(name).is_some_and(|(blob, _)| images.contains_key(blob))
            });
            crate::memory::release_freed();
        }
        dropped
    }

    /// When idle images are next due a look, if any are waiting to be dropped.
    pub(super) fn idle_images_due(&self) -> Option<Instant> {
        self.images_swept.filter(|(_, waiting)| *waiting).map(|(at, _)| at + IDLE_IMAGE_SWEEP)
    }

    /// Drop the least recently wanted images no node shows, while those take
    /// more than [`IMAGE_CACHE_BYTES`].
    pub(super) fn evict_images(&mut self) {
        let shown = self.shown_images();
        let size = |c: &Cached| c.image.as_ref().map_or(0, |i| i.rgba.len());
        let mut idle: Vec<(u64, String, usize)> = self
            .images
            .iter()
            .filter(|(h, _)| !shown.contains(*h))
            .map(|(h, c)| (c.used, h.clone(), size(c)))
            .collect();
        let mut total: usize = idle.iter().map(|i| i.2).sum();
        idle.sort();
        for (_, hash, bytes) in idle {
            if total <= IMAGE_CACHE_BYTES {
                break;
            }
            self.images.remove(&hash);
            self.blob_ok.retain(|(_, h)| *h != hash);
            total -= bytes;
        }
    }
}

/// Makes `hash`'s need in `needs` at least `need`.
fn most<'a>(needs: &mut HashMap<&'a str, (u32, u32)>, hash: &'a str, need: (u32, u32)) {
    let n = needs.entry(hash).or_insert(need);
    *n = (n.0.max(need.0), n.1.max(need.1));
}
