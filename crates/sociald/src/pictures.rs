//! The pictures of a post, read from db as the app that posts them, so an app
//! can't have sociald publish a picture it couldn't read itself.
//!
//! They're posted byte for byte and never decoded here: sociald holds the
//! accounts' sign-ins, so it only tells a PNG or JPEG by its first bytes and
//! counts them. Making a picture small enough is the app's part.

use bus_client::service::error;
use protocol::BusError;
use protocol::bus::code as bus_code;
use protocol::social::{BLUESKY_MAX_ALT, BLUESKY_MAX_IMAGE_BYTES, BLUESKY_MAX_IMAGES, PostImage, code};

use crate::bluesky::{Picture, picture_type};
use crate::db::Db;
use crate::facets;

/// `images`, read and checked, or why they can't be posted.
pub async fn read(db: &Db, images: Vec<PostImage>, app: Option<&str>) -> Result<Vec<Picture>, BusError> {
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
        let bytes = db.read_blob(&i.blob, app, BLUESKY_MAX_IMAGE_BYTES).await?;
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
