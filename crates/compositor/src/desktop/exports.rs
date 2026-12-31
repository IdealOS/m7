//! Canvases exported as files (`export_canvas`; see [`crate::export`]): their pictures
//! are fetched whole from `db` first, then the file is written on another thread.

use std::sync::Arc;

use protocol::scene::{ExportCanvasParams, ExportSheet};

use super::*;
use crate::export::{self, Format, Sheet};

/// An export waiting for its pictures.
pub(super) struct Export {
    request: u64,
    /// Who asked, as blobs are fetched for them.
    app: Option<String>,
    waiting: HashSet<String>,
    canvases: Vec<NodeId>,
    /// The pictures whose bytes came, and their sizes.
    bytes: Vec<(String, Vec<u8>)>,
    sizes: export::Sizes,
    /// How many didn't come, or can't be read.
    missing: u32,
    format: Format,
    title: String,
    /// What its pages go on, if not a page each.
    on: Vec<ExportSheet>,
}

/// What it takes to write a file: done off the frame loop's thread.
pub struct Job {
    sheets: Vec<Sheet>,
    /// Its pictures' files.
    bytes: Vec<(String, Vec<u8>)>,
    missing: u32,
    fonts: FontSystem,
    format: Format,
    title: String,
    /// What its pages go on, if not a page each.
    on: Vec<ExportSheet>,
}

impl Job {
    pub fn run(mut self) -> Result<export::Made, String> {
        let mut pictures = std::collections::HashMap::new();
        for (hash, bytes) in std::mem::take(&mut self.bytes) {
            match export::picture(&bytes) {
                Ok(p) => drop(pictures.insert(hash, Arc::new(p))),
                Err(e) => log::warn!("export: picture {}: {e}", hash.get(..12).unwrap_or(&hash)),
            }
        }
        let mut made =
            export::write(&self.sheets, &pictures, &mut self.fonts, self.format, &self.title, &self.on)?;
        if self.missing > 0 {
            *made.left_out.entry(export::NO_PICTURE).or_default() += self.missing;
        }
        Ok(made)
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Job({:?}, {} pages)", self.format, self.sheets.len())
    }
}

/// No two are the same.
impl PartialEq for Job {
    fn eq(&self, _: &Job) -> bool {
        false
    }
}

impl Desktop {
    /// Start the export `p` asks for; request `request` is answered when it's done.
    pub(super) fn export(
        &mut self,
        request: u64,
        from: &Sender,
        p: ExportCanvasParams,
    ) -> Result<(), String> {
        if !self.apps.owned_by(p.window, from) {
            return Err(format!("no window {} of yours", p.window));
        }
        if p.canvases.is_empty() || p.canvases.len() > export::MAX_PAGES {
            return Err(format!("export 1 to {} canvases", export::MAX_PAGES));
        }
        export::check(&p.sheets, p.format)?;
        if p.format != Format::Pdf && p.canvases.len() > 1 {
            return Err("an SVG, a JPEG or a PNG is one canvas; a PDF can have several".into());
        }
        let mut canvases = Vec::with_capacity(p.canvases.len());
        for &own in &p.canvases {
            let node = self.apps.scene_node(p.window, own).ok_or_else(|| format!("no node {own}"))?;
            if self.scene.node(node).is_none_or(|n| n.kind != protocol::NodeKind::Canvas)
                && self.layout.flow(node).is_none()
            {
                return Err(format!("node {own} is not a canvas or a document"));
            }
            canvases.push(node);
        }
        let app = match from {
            Sender::App { app, .. } => Some(app.clone()),
            _ => None,
        };
        // Those off screen may not be loaded, or be smaller than they are.
        let waiting: HashSet<String> = canvases
            .iter()
            .flat_map(|&c| match self.layout.flow(c) {
                Some(f) => {
                    let mut all: Vec<String> =
                        f.rich.pictures().filter(|b| is_blob_hash(b)).map(str::to_owned).collect();
                    // And those placed on its pages.
                    for on in self.canvases_on(c) {
                        all.extend(self.scene.pictures_on(on));
                    }
                    all
                }
                None => self.scene.pictures_on(c),
            })
            .collect();
        for hash in &waiting {
            self.outbox.push(Out::FetchBlob { hash: hash.clone(), app: app.clone() });
        }
        self.exports.push(Export {
            request,
            app,
            waiting,
            canvases,
            bytes: Vec::new(),
            sizes: Default::default(),
            missing: 0,
            format: p.format,
            title: p.title,
            on: p.sheets,
        });
        self.start_exports();
        Ok(())
    }

    /// Give blob `hash` to the exports waiting for it. Whether any was.
    pub(super) fn picture_for_export(
        &mut self,
        hash: &str,
        app: &Option<String>,
        result: &Result<Vec<u8>, String>,
    ) -> bool {
        let mut any = false;
        for e in self.exports.iter_mut().filter(|e| e.app == *app) {
            if e.waiting.remove(hash) {
                any = true;
                match result {
                    Ok(bytes) => {
                        // Not one it can read: its placeholder is drawn.
                        match crate::image::natural_size(bytes) {
                            Ok(size) => {
                                e.sizes.insert(hash.to_owned(), size);
                                e.bytes.push((hash.to_owned(), bytes.clone()));
                            }
                            Err(_) => e.missing += 1,
                        }
                    }
                    // Left out, and said so.
                    Err(why) => {
                        log::warn!("export: picture {}: {why}", hash.get(..12).unwrap_or(hash));
                        e.missing += 1;
                    }
                }
            }
        }
        any
    }

    /// Write those with all their pictures.
    pub(super) fn start_exports(&mut self) {
        if self.exports.iter().all(|e| !e.waiting.is_empty()) {
            return;
        }
        self.relayout();
        let (ready, rest): (Vec<Export>, _) =
            std::mem::take(&mut self.exports).into_iter().partition(|e| e.waiting.is_empty());
        self.exports = rest;
        for e in ready {
            let mut sheets: Result<Vec<Sheet>, String> = Ok(Vec::new());
            for &c in &e.canvases {
                let made = match self.layout.flow(c) {
                    Some(_) => self.document_sheets(c, &e.sizes),
                    None => self.scene.sheet(c, &e.sizes).map(|s| vec![s]),
                };
                sheets = sheets.and_then(|mut all| {
                    all.extend(made?);
                    if all.len() > export::MAX_PAGES {
                        return Err(format!("a PDF has at most {} pages", export::MAX_PAGES));
                    }
                    Ok(all)
                });
            }
            let out = match sheets {
                Ok(sheets) => {
                    let fonts = osfonts::like(self.layout.fonts());
                    let missing = e.missing;
                    let (bytes, format, title, on) = (e.bytes, e.format, e.title, e.on);
                    let job = Job { sheets, bytes, missing, fonts, format, title, on };
                    Out::Export { id: e.request, job: Box::new(job) }
                }
                Err(message) => {
                    let code = protocol::bus::code::BAD_REQUEST.into();
                    Out::Respond { id: e.request, result: Err(BusError { code, message }) }
                }
            };
            self.outbox.push(out);
        }
    }
}
