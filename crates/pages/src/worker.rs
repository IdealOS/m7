//! `page-worker`: makes one page's PDF, sandboxed, then exits.
//!
//! printd starts it with one end of a socket pair as its standard input, and writes a
//! [`Job`] there (its length as four bytes, then JSON) and the pictures' bytes, one
//! after another. The worker answers with a [`Done`] the same way, then the PDF.

use std::io::{self, Read, Write};
use std::time::Duration;

use protocol::print::PrintPage;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{Made, Paper, Pictures};

/// The address space a worker may use.
pub const MEMORY: u64 = 512 * 1024 * 1024;
/// The Unix user workers run as, when printd runs as root: it owns nothing.
pub const USER: u32 = 61_014;
/// How long making a PDF may take.
pub const TIME: Duration = Duration::from_secs(60);
/// The most bytes of pictures sent with a page; what's over is left out.
pub const MAX_PICTURES: u64 = 64 * 1024 * 1024;
/// The biggest PDF taken from a worker.
pub const MAX_PDF: u64 = 128 * 1024 * 1024;
/// The longest header: a bus message holds less.
const MAX_HEADER: u32 = 8 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Job {
    pub page: PrintPage,
    pub paper: Paper,
    /// The pictures that follow: each one's name, in lower case, and length.
    pub pictures: Vec<(String, u64)>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Done {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub pages: u32,
    /// The length of the PDF that follows.
    #[serde(default)]
    pub len: u64,
}

pub fn write(mut out: impl Write, what: &impl Serialize) -> io::Result<()> {
    let header = serde_json::to_vec(what).map_err(io::Error::other)?;
    let len = u32::try_from(header.len()).ok().filter(|&n| n <= MAX_HEADER);
    let len = len.ok_or_else(|| io::Error::other("the page is too big"))?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(&header)
}

pub fn read<T: DeserializeOwned>(mut from: impl Read) -> io::Result<T> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len);
    if len > MAX_HEADER {
        return Err(io::Error::other(format!("a {len}-byte header")));
    }
    let mut header = vec![0; len as usize];
    from.read_exact(&mut header)?;
    serde_json::from_slice(&header).map_err(io::Error::other)
}

/// The worker's side: read a job from `sock` and answer it.
pub fn serve<S: Read + Write>(mut sock: S) -> io::Result<()> {
    let job: Job = read(&mut sock)?;
    let mut pictures = Pictures::new();
    for (name, len) in job.pictures {
        if len > MAX_PICTURES {
            return Err(io::Error::other(format!("a {len}-byte picture")));
        }
        let mut bytes = vec![0; len as usize];
        sock.read_exact(&mut bytes)?;
        pictures.insert(name, bytes);
    }
    match crate::make(job.page, &pictures, job.paper, &mut osfonts::system()) {
        Ok(Made { pdf, pages }) => {
            write(&mut sock, &Done { pages, len: pdf.len() as u64, error: None })?;
            sock.write_all(&pdf)
        }
        Err(why) => write(&mut sock, &Done { error: Some(why), ..Done::default() }),
    }
}
