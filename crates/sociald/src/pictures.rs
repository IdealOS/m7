//! The pictures of a post, read from db as the app that posts them, so an app
//! can't have sociald publish a picture it couldn't read itself.
//!
//! They're posted byte for byte and never decoded here: sociald holds the
//! accounts' sign-ins, so it only tells a PNG or JPEG by its first bytes and
//! counts them. Making a picture small enough is the app's part.

use std::collections::BTreeMap;
use std::io::Read;

use bus_client::service::{error, put_blob, share_blob};
use bus_client::{CallError, Client};
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::db;
use protocol::social::{BLUESKY_MAX_ALT, BLUESKY_MAX_IMAGE_BYTES, BLUESKY_MAX_IMAGES, PostImage, code};
use serde_json::json;

use crate::bluesky::{Picture, picture_type};
use crate::facets;

/// Where pictures' blobs are: db, or a map in tests.
pub enum Blobs {
    Db(Client),
    Memory(BTreeMap<String, Vec<u8>>),
}

impl Blobs {
    /// Keep `bytes` for `app` to read for a while: their hash.
    pub async fn keep(&self, bytes: Vec<u8>, app: Option<&str>) -> Result<String, String> {
        let bus = match self {
            Blobs::Memory(_) => return Ok(format!("{} bytes", bytes.len())),
            Blobs::Db(bus) => bus,
        };
        let hash = put_blob(bus, bytes).await?;
        if let Some(app) = app {
            share_blob(bus, &hash, app, crate::thumbs::KEEP_MS).await?;
        }
        Ok(hash)
    }

    /// Up to `max` + 1 bytes of blob `hash`, read as `app` if an app asked.
    async fn read(&self, hash: &str, app: Option<&str>, max: usize) -> Result<Vec<u8>, BusError> {
        let bus = match self {
            Blobs::Memory(m) => {
                return m.get(hash).cloned().ok_or_else(|| error(crate::NOT_FOUND, "no such picture"));
            }
            Blobs::Db(bus) => bus,
        };
        let mut params = json!({"hash": hash});
        if let Some(app) = app {
            params["as"] = json!(app);
        }
        let mut reply = bus
            .request_with(db::SERVICE, db::method::GET_BLOB, params, Vec::new(), None)
            .await
            .map_err(|e| match e {
            CallError::Bus(e) => e,
            CallError::Disconnected => error(bus_code::SERVICE_GONE, "sociald lost the bus"),
        })?;
        let unreadable = |why: String| error(code::UNAVAILABLE, format!("couldn't read a picture: {why}"));
        let fd = reply.fds.pop().ok_or_else(|| unreadable("db sent no file".into()))?;
        tokio::task::spawn_blocking(move || {
            let mut bytes = Vec::new();
            std::fs::File::from(fd).take(max as u64 + 1).read_to_end(&mut bytes).map(|_| bytes)
        })
        .await
        .map_err(|e| unreadable(e.to_string()))?
        .map_err(|e| unreadable(e.to_string()))
    }
}

/// `images`, read and checked, or why they can't be posted.
pub async fn read(
    blobs: &Blobs,
    images: Vec<PostImage>,
    app: Option<&str>,
) -> Result<Vec<Picture>, BusError> {
    let bad = |why: String| error(bus_code::BAD_REQUEST, why);
    if images.len() > BLUESKY_MAX_IMAGES {
        return Err(bad(format!("a post takes at most {BLUESKY_MAX_IMAGES} pictures")));
    }
    for i in &images {
        if i.width == 0 || i.height == 0 {
            return Err(bad("a picture's width and height, in pixels".into()));
        }
        if facets::graphemes(&i.alt) > BLUESKY_MAX_ALT {
            return Err(bad(format!("a picture's description is at most {BLUESKY_MAX_ALT} characters")));
        }
    }
    let mut pictures = Vec::with_capacity(images.len());
    for i in images {
        let bytes = blobs.read(&i.blob, app, BLUESKY_MAX_IMAGE_BYTES).await?;
        if bytes.len() > BLUESKY_MAX_IMAGE_BYTES {
            let mb = BLUESKY_MAX_IMAGE_BYTES / 1_000_000;
            return Err(error(code::TOO_BIG, format!("Bluesky takes pictures of at most {mb} MB")));
        }
        let mime = picture_type(&bytes).ok_or_else(|| bad("a picture to post is a PNG or JPEG".into()))?;
        pictures.push(Picture {
            mime,
            bytes: bytes.into(),
            alt: i.alt.trim().into(),
            width: i.width,
            height: i.height,
        });
    }
    Ok(pictures)
}
