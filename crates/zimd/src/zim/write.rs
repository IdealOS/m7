//! Writing small ZIM archives, for tests and screenshots: the newer layout
//! (6.1, everything in `C/`), its articles in one zstd cluster and its
//! metadata and title listing in an uncompressed one, as Kiwix's are.

use super::header::{MAGIC, SIZE};

/// The MIME types written, by index.
const MIMES: [&str; 3] = ["text/html", "text/plain", "application/octet-stream+zimlisting"];
const HTML: u16 = 0;
const TEXT: u16 = 1;
const LISTING: u16 = 2;

enum Content {
    Html(String),
    Redirect(String),
}

/// An archive being made: add articles, redirects and metadata, then [`Writer::bytes`].
#[derive(Default)]
pub struct Writer {
    articles: Vec<(String, String, Content)>,
    metadata: Vec<(String, String)>,
    main: Option<String>,
}

/// An entry as written: its namespace and path, title, and what it holds.
struct Out {
    ns: u8,
    path: String,
    title: String,
    /// A blob (its cluster and number, and MIME), or the path redirected to.
    what: Result<(u32, u32, u16), String>,
}

impl Writer {
    pub fn new() -> Writer {
        Writer::default()
    }

    /// An article at `path` (in `C/`), titled `title`.
    pub fn article(&mut self, path: &str, title: &str, html: &str) -> &mut Writer {
        self.articles.push((path.into(), title.into(), Content::Html(html.into())));
        self
    }

    /// A redirect at `path` to the article at `target`.
    pub fn redirect(&mut self, path: &str, title: &str, target: &str) -> &mut Writer {
        self.articles.push((path.into(), title.into(), Content::Redirect(target.into())));
        self
    }

    /// Metadata `name` (in `M/`), such as `Title`.
    pub fn metadata(&mut self, name: &str, value: &str) -> &mut Writer {
        self.metadata.push((name.into(), value.into()));
        self
    }

    /// The main page: the article at `path`.
    pub fn main(&mut self, path: &str) -> &mut Writer {
        self.main = Some(path.into());
        self
    }

    /// The archive's bytes.
    pub fn bytes(&self) -> Vec<u8> {
        // Cluster 0: the articles, compressed. Cluster 1: metadata and the listing.
        let mut articles: Vec<Vec<u8>> = Vec::new();
        let mut plain: Vec<Vec<u8>> = Vec::new();
        let mut entries: Vec<Out> = Vec::new();
        for (path, title, content) in &self.articles {
            let what = match content {
                Content::Html(html) => {
                    articles.push(html.as_bytes().to_vec());
                    Ok((0, articles.len() as u32 - 1, HTML))
                }
                Content::Redirect(target) => Err(target.clone()),
            };
            entries.push(Out { ns: b'C', path: path.clone(), title: title.clone(), what });
        }
        for (name, value) in &self.metadata {
            plain.push(value.as_bytes().to_vec());
            let what = Ok((1, plain.len() as u32 - 1, TEXT));
            entries.push(Out { ns: b'M', path: name.clone(), title: String::new(), what });
        }
        // The listing's blob is filled in once the order is known.
        plain.push(Vec::new());
        let listing_blob = plain.len() as u32 - 1;
        let listing = "listing/titleOrdered/v1";
        entries.push(Out {
            ns: b'X',
            path: listing.into(),
            title: String::new(),
            what: Ok((1, listing_blob, LISTING)),
        });
        entries.sort_by(|a, b| (a.ns, &a.path).cmp(&(b.ns, &b.path)));

        let index_of = |ns: u8, path: &str| entries.iter().position(|e| e.ns == ns && e.path == path);
        let mut by_title: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].ns == b'C').collect();
        by_title.sort_by(|&a, &b| {
            let t = |i: usize| if entries[i].title.is_empty() { &entries[i].path } else { &entries[i].title };
            t(a).cmp(t(b))
        });
        plain[listing_blob as usize] = by_title.iter().flat_map(|&i| (i as u32).to_le_bytes()).collect();

        // Each entry's dirent.
        let dirents: Vec<Vec<u8>> = entries
            .iter()
            .map(|e| {
                let mut d = Vec::new();
                match &e.what {
                    Ok((cluster, blob, mime)) => {
                        d.extend(mime.to_le_bytes());
                        d.extend([0, e.ns, 0, 0, 0, 0]);
                        d.extend(cluster.to_le_bytes());
                        d.extend(blob.to_le_bytes());
                    }
                    Err(target) => {
                        let to = index_of(b'C', target).expect("a redirect to an article that's there");
                        d.extend(super::dirent::REDIRECT.to_le_bytes());
                        d.extend([0, e.ns, 0, 0, 0, 0]);
                        d.extend((to as u32).to_le_bytes());
                    }
                }
                d.extend(e.path.as_bytes());
                d.push(0);
                d.extend(e.title.as_bytes());
                d.push(0);
                d
            })
            .collect();

        let clusters = [compressed(&cluster(&articles)), uncompressed(&cluster(&plain))];
        let mime_list: Vec<u8> = MIMES.iter().flat_map(|m| m.bytes().chain([0])).chain([0]).collect();

        let path_ptr_pos = (SIZE + mime_list.len()) as u64;
        let cluster_ptr_pos = path_ptr_pos + 8 * entries.len() as u64;
        let mut at = cluster_ptr_pos + 8 * clusters.len() as u64;
        let mut path_ptrs = Vec::new();
        for d in &dirents {
            path_ptrs.extend(at.to_le_bytes());
            at += d.len() as u64;
        }
        let mut cluster_ptrs = Vec::new();
        for c in &clusters {
            cluster_ptrs.extend(at.to_le_bytes());
            at += c.len() as u64;
        }

        let main = self
            .main
            .as_deref()
            .map(|p| index_of(b'C', p).expect("a main page that's there") as u32)
            .unwrap_or(u32::MAX);
        let mut out = Vec::new();
        out.extend(MAGIC.to_le_bytes());
        out.extend(6u16.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend([7u8; 16]);
        out.extend((entries.len() as u32).to_le_bytes());
        out.extend((clusters.len() as u32).to_le_bytes());
        out.extend(path_ptr_pos.to_le_bytes());
        out.extend(u64::MAX.to_le_bytes());
        out.extend(cluster_ptr_pos.to_le_bytes());
        out.extend((SIZE as u64).to_le_bytes());
        out.extend(main.to_le_bytes());
        out.extend(u32::MAX.to_le_bytes());
        // No checksum.
        out.extend(0u64.to_le_bytes());
        assert_eq!(out.len(), SIZE);
        out.extend(mime_list);
        out.extend(path_ptrs);
        out.extend(cluster_ptrs);
        for d in dirents {
            out.extend(d);
        }
        for c in clusters {
            out.extend(c);
        }
        out
    }
}

/// A cluster's offset table and blobs, uncompressed.
fn cluster(blobs: &[Vec<u8>]) -> Vec<u8> {
    let mut offset = 4 * (blobs.len() as u32 + 1);
    let mut out = offset.to_le_bytes().to_vec();
    for b in blobs {
        offset += b.len() as u32;
        out.extend(offset.to_le_bytes());
    }
    for b in blobs {
        out.extend(b);
    }
    out
}

fn compressed(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![5];
    out.extend(ruzstd::encoding::compress_to_vec(payload, ruzstd::encoding::CompressionLevel::Fastest));
    out
}

fn uncompressed(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![1];
    out.extend(payload);
    out
}
