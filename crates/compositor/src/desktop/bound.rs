//! Widgets bound to documents and blobs: loading them, changes from the database, and grants.

use super::*;

impl Desktop {
    /// Fetch the documents behind any newly created bound text fields, and the
    /// blobs behind new images.
    pub(super) fn load_bound(&mut self, created: &[NodeId]) {
        for &node in created {
            if self.kind(node) == Some(NodeKind::Image)
                && let Some(hash) = self.prop(node, "blob").and_then(Value::as_str).map(str::to_owned)
            {
                // (Decoded again bigger if this node needs it: see size_images.)
                if let Some((w, h)) = self.want_blob(node, hash) {
                    self.set(node, json!({"_iw": w, "_ih": h, "_px": true}));
                    if self.apps.listens_for_state(node) {
                        self.event(node, "state", json!("shown"));
                    }
                }
                continue;
            }
            if self.kind(node) == Some(NodeKind::Path)
                && let Some(hash) = self.prop(node, "blob").and_then(Value::as_str).map(str::to_owned)
            {
                self.want_path(node, hash);
                continue;
            }
            if self.kind(node) == Some(NodeKind::Shader) {
                for key in ["blob", "backdrop"] {
                    if let Some(hash) = self.prop(node, key).and_then(Value::as_str).map(str::to_owned) {
                        self.want_blob(node, hash);
                    }
                }
                continue;
            }
            if self.kind(node) == Some(NodeKind::Html) {
                self.want_html_pictures(node);
                self.size_html_images(node);
                continue;
            }
            if self.kind(node) == Some(NodeKind::Terminal) {
                self.attach_terminal(node);
                continue;
            }
            if self.kind(node) == Some(NodeKind::Surface) {
                self.new_surface(node);
                continue;
            }
            if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) {
                continue;
            }
            let Some(doc) = self.prop(node, "bind").and_then(|b| b.get("doc")).and_then(Value::as_str) else {
                continue;
            };
            let mut params = json!({"id": doc});
            self.act_for(node, &mut params);
            self.request(Some(Pending::Bind(node)), "db", "get", params);
        }
    }

    /// Blob `hash`, for node `node`: its natural size if it's decoded and the
    /// node's app may see it; otherwise fetched as the app (unless it already is).
    pub(super) fn want_blob(&mut self, node: NodeId, hash: String) -> Option<(u32, u32)> {
        // Only well-formed hashes go to dbd (and into log lines).
        if !is_blob_hash(&hash) {
            log::warn!(
                "a node names {:?}, which isn't a blob hash",
                hash.chars().take(16).collect::<String>()
            );
            return None;
        }
        let who = self.apps.app_of(node).map(str::to_owned);
        let key = (who.clone(), hash.clone());
        self.uses += 1;
        let cached = self.images.get_mut(&hash).and_then(|c| {
            c.used = self.uses;
            c.image.is_some().then_some(c.natural)
        });
        match cached {
            Some(size) if self.blob_ok.contains(&key) => return Some(size),
            // Not yet checked for this app, or not loaded yet: fetch as the app.
            _ if self.fetching.insert(key) => self.outbox.push(Out::FetchBlob { hash, app: who }),
            _ => {}
        }
        None
    }

    /// Path node `node`'s geometry from blob `hash`: drawn now if it's parsed
    /// and the node's app may read it, otherwise fetched as the app.
    fn want_path(&mut self, node: NodeId, hash: String) {
        if !is_blob_hash(&hash) {
            self.event(node, "error", json!({"message": "blob isn't a blob hash"}));
            return;
        }
        let who = self.apps.app_of(node).map(str::to_owned);
        let key = (who.clone(), hash.clone());
        if crate::paths::has_blob(&hash) && self.blob_ok.contains(&key) {
            self.path_arrived(node, &hash);
        } else {
            self.set(node, json!({"_path": Value::Null}));
            if self.fetching.insert(key) {
                self.outbox.push(Out::FetchBlob { hash, app: who });
            }
        }
    }

    /// Path node `node`'s blob `hash` is parsed (or refused): draw it, or tell
    /// the app why not.
    pub(super) fn path_arrived(&mut self, node: NodeId, hash: &str) {
        match crate::paths::blob(hash) {
            Some(_) => self.set(node, json!({"_path": true})),
            None => {
                self.set(node, json!({"_path": Value::Null}));
                let why = crate::paths::blob_error(hash).unwrap_or_else(|| "path blob not loaded".into());
                self.event(node, "error", json!({"message": why}));
            }
        }
    }

    /// The path nodes drawing blob `hash` for `app`.
    pub(super) fn path_nodes(&self, hash: &str, app: &Option<String>) -> Vec<NodeId> {
        self.scene
            .ids()
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::Path)
                    && self.prop(id, "blob").and_then(Value::as_str) == Some(hash)
                    && app.as_deref() == self.apps.app_of(id)
            })
            .collect()
    }

    /// Whether node `id` shows blob `hash`: an image's `blob`, a shader's
    /// `blob` or `backdrop`, or one of an html node's `images`.
    pub(super) fn shows_blob(&self, id: NodeId, hash: &str) -> bool {
        self.blobs_of(id).any(|b| b == hash)
    }

    /// The blobs node `id` shows (see [`Desktop::shows_blob`]).
    pub(super) fn blobs_of(&self, id: NodeId) -> impl Iterator<Item = &str> {
        let keys: &[&str] = match self.kind(id) {
            Some(NodeKind::Image) => &["blob"],
            Some(NodeKind::Shader) => &["blob", "backdrop"],
            _ => &[],
        };
        let html = match self.kind(id) {
            Some(NodeKind::Html) => self.prop(id, "images").and_then(Value::as_object),
            _ => None,
        };
        keys.iter()
            .filter_map(move |k| self.prop(id, k).and_then(Value::as_str))
            .chain(html.into_iter().flat_map(|m| m.values().filter_map(Value::as_str)))
    }

    /// Note in html node `id`'s `_sizes` the size of each of its pictures whose
    /// pixels are ready (and its app may see), by Content-ID in lower case: it
    /// lays out at them, and draws those.
    pub(super) fn size_html_images(&mut self, id: NodeId) {
        let Some(images) = self.prop(id, "images").and_then(Value::as_object) else {
            if self.prop(id, "_sizes").is_some() || self.prop(id, "_ready").is_some() {
                self.set(id, json!({"_sizes": Value::Null, "_ready": Value::Null}));
            }
            return;
        };
        let app = self.apps.app_of(id).map(str::to_owned);
        // Found in the doc shown now, or not at all.
        let fixed = match (self.fixed_pictures.get(&id), self.scene.html_doc(id)) {
            (Some((d, f)), Some(doc)) if std::sync::Arc::ptr_eq(d, doc) => f.clone(),
            _ => Default::default(),
        };
        let mut sizes = serde_json::Map::new();
        // Pictures whose size attributes fix their boxes, and which are the
        // shape those give: drawn, but not laid out again for (#1045).
        let mut ready = serde_json::Map::new();
        for (cid, hash) in images {
            let Some(hash) = hash.as_str() else { continue };
            if let Some(c) = self.images.get(hash)
                && c.image.is_some()
                && self.blob_ok.contains(&(app.clone(), hash.to_owned()))
            {
                let cid = cid.to_ascii_lowercase();
                if fixed.get(&cid).is_some_and(|&r| crate::html::same_shape(r, c.natural)) {
                    ready.insert(cid, Value::Bool(true));
                } else {
                    sizes.insert(cid, json!([c.natural.0, c.natural.1]));
                }
            }
        }
        let (sizes, ready) = (Value::Object(sizes), Value::Object(ready));
        if self.prop(id, "_sizes") != Some(&sizes) {
            self.set(id, json!({"_sizes": sizes}));
        }
        if self.prop(id, "_ready") != Some(&ready) {
            self.set(id, json!({"_ready": ready}));
        }
    }

    // --- Surfaces ----------------------------------------------------------------

    /// A part of the live query following bound field `node`'s document.
    pub(super) fn doc_changed(&mut self, node: NodeId, event: Value) {
        use protocol::db::{Doc, WatchEvent};
        let (doc, as_of): (Option<Doc>, _) = match serde_json::from_value::<WatchEvent>(event) {
            Ok(WatchEvent::Initial { docs, as_of, .. }) => (docs.into_iter().next(), as_of),
            Ok(WatchEvent::Diff { added, changed, as_of, .. }) => {
                (added.into_iter().chain(changed).next(), as_of)
            }
            // Deleted: leave the text as it was, to type into or copy from.
            Err(_) => (None, None),
        };
        let Some(doc) = doc else { return };
        let Some(path) = self.prop(node, "bind").and_then(|b| b.get("path")).and_then(Value::as_str) else {
            return;
        };
        let mut at = None::<&Value>;
        for (i, key) in path.split('.').enumerate() {
            at = if i == 0 { doc.data.get(key) } else { at.and_then(|v| v.get(key)) };
        }
        let text = at.and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(f) = self.follows.get_mut(&node) else { return };
        if f.current(as_of) {
            f.held = None;
            self.take_bound_text(node, &text);
        } else if f.held.as_ref().is_none_or(|(_, held)| as_of >= *held) {
            // Held until the edits are answered and a part as new as them comes.
            // One older than the field's own edits is replaced by the part their
            // writes bring, which is newer.
            f.held = Some((text, as_of));
        }
    }

    /// Show `text`, which bound field `node`'s document now holds, if it isn't
    /// what's shown already (an echo of the field's own edits is), keeping the
    /// caret and selection where they were, and tell the app.
    pub(super) fn take_bound_text(&mut self, node: NodeId, text: &str) {
        if self.scene.node(node).is_none() || self.text_value(node) == text {
            return;
        }
        self.set(node, json!({"_value": text}));
        if let Some(e) = self.edits.get_mut(&node) {
            e.follow(text);
        }
        self.apps.reported(node, json!(text));
        self.event(node, "change", json!(text));
        if self.focus == Some(node) {
            self.show_caret(node);
        }
    }

    /// Read bound field `node`'s document again, to show what it really holds.
    pub(super) fn resync(&mut self, node: NodeId) {
        let Some(doc) = self.prop(node, "bind").and_then(|b| b.get("doc")).and_then(Value::as_str) else {
            return;
        };
        let mut params = json!({"id": doc});
        self.act_for(node, &mut params);
        self.request(Some(Pending::Resync(node)), "db", "get", params);
    }

    /// The text at bound field `node`'s path in `doc`, a document as `db get`
    /// answers it.
    pub(super) fn bound_text_in(&self, node: NodeId, doc: &Value) -> String {
        let path =
            self.prop(node, "bind").and_then(|b| b.get("path")).and_then(Value::as_str).unwrap_or_default();
        let mut at = doc.get("data");
        for key in path.split('.') {
            at = at.and_then(|v| v.get(key));
        }
        at.and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// If an app owns `node`, ask `db` to treat the request as that app's: the
    /// compositor reads and writes documents for an app only as the app may.
    pub(super) fn act_for(&self, node: NodeId, params: &mut Value) {
        if let (Some(app), Some(p)) = (self.apps.app_of(node), params.as_object_mut()) {
            p.insert("as".into(), json!(app));
        }
    }

    /// A new grant table: keep it if it's newer, and forget which blobs the apps
    /// whose grants changed were allowed (their images check again).
    pub(super) fn take_grants(&mut self, table: GrantsResult) {
        if table.version < self.grants_version {
            return;
        }
        self.grants_version = table.version;
        let new = protocol::perm::by_app(&table.grants);
        let old = std::mem::replace(&mut self.grants, new);
        let changed = |app: &String| old.get(app) != self.grants.get(app);
        self.blob_ok.retain(|(app, _)| !app.as_ref().is_some_and(changed));
        // Images of those apps go blank until checked again.
        let recheck: Vec<NodeId> = self
            .scene
            .ids()
            .filter(|&id| {
                matches!(
                    self.kind(id),
                    Some(NodeKind::Image | NodeKind::Shader | NodeKind::Html | NodeKind::Path)
                ) && self.apps.app_of(id).is_some_and(|a| old.get(a) != self.grants.get(a))
            })
            .collect();
        for &id in &recheck {
            self.set(id, json!({"_iw": 0, "_ih": 0, "_px": Value::Null, "_path": Value::Null}));
        }
        self.load_bound(&recheck);
    }

    // --- Permission prompts ------------------------------------------------------
}
