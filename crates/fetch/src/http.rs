//! One HTTP/1.1 GET (or a form's POST) over TLS, to an address already checked, read with a
//! deadline and size caps. Only as much HTTP as fetching a feed needs: no
//! keep-alive, no cookies, gzip as the only encoding.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Instant;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};

use protocol::progress::Reporter;

use crate::{Error, Policy, Progress, Request, Url};

/// A response, gzip undone. The body is empty for a redirect or a 304.
pub(crate) struct Raw {
    pub status: u16,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Raw {
    /// The first header called `name` (lower case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

/// The longest chunk-size or trailer line accepted.
const MAX_LINE: usize = 1024;

#[allow(clippy::too_many_arguments)]
pub(crate) fn get(
    url: &Url,
    addrs: &[SocketAddr],
    req: &Request,
    post: Option<&str>,
    conditional: bool,
    policy: &Policy,
    deadline: Instant,
    progress: &mut dyn FnMut(Progress),
) -> Result<Raw, Error> {
    let sock = connect(addrs, deadline)?;
    let mut conn = handshake(url, sock, policy, deadline)?;
    conn.write_all(request(url, req, post, conditional, policy).as_bytes())
        .map_err(|e| io_error(e, deadline))?;
    conn.flush().map_err(|e| io_error(e, deadline))?;
    let mut r = BufReader::with_capacity(16 * 1024, conn);

    let (status, headers) = loop {
        let (status, headers) = head(&mut r, policy.max_headers, deadline)?;
        match status {
            101 => return Err(Error::Protocol("a protocol switch".into())),
            100..=199 => continue,
            _ => break (status, headers),
        }
    };
    let mut raw = Raw { status, headers, body: Vec::new() };
    if matches!(status, 204 | 304 | 301 | 302 | 303 | 307 | 308) {
        return Ok(raw);
    }
    let total = if raw.header("transfer-encoding").is_some() {
        None
    } else {
        raw.header("content-length").and_then(|l| l.parse::<u64>().ok())
    };
    let mut reporter = Reporter::new(progress);
    let mut counted = Counted { inner: &mut r, done: 0, total, reporter: &mut reporter };
    let body = body(&mut counted, &raw, policy.max_body, deadline)?;
    counted.end();
    raw.body = match raw.header("content-encoding").map(|e| e.trim().to_ascii_lowercase()) {
        None => body,
        Some(e) if e.is_empty() || e == "identity" => body,
        Some(e) if e == "gzip" || e == "x-gzip" => gunzip(&body, policy.max_body)?,
        Some(e) => return Err(Error::Protocol(format!("an encoding not asked for: {e}"))),
    };
    Ok(raw)
}

fn connect(addrs: &[SocketAddr], deadline: Instant) -> Result<TcpStream, Error> {
    let mut last = None;
    for addr in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        match TcpStream::connect_timeout(addr, left) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(Error::Timeout),
            Err(e) => last = Some(format!("{addr}: {e}")),
        }
    }
    Err(Error::Connect(last.unwrap_or_else(|| "no addresses".into())))
}

/// The connection, read and written with the time left before `deadline`.
pub(crate) struct Conn {
    tls: StreamOwned<ClientConnection, TcpStream>,
    deadline: Instant,
}

impl Conn {
    fn arm(&mut self) -> io::Result<()> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.tls.sock.set_read_timeout(Some(left))?;
        self.tls.sock.set_write_timeout(Some(left))
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.arm()?;
        self.tls.read(buf)
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.arm()?;
        self.tls.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.arm()?;
        self.tls.flush()
    }
}

fn handshake(url: &Url, mut sock: TcpStream, policy: &Policy, deadline: Instant) -> Result<Conn, Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Connect(e.to_string()))?
        .with_root_certificates(policy.roots.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(url.host.clone()).map_err(|_| Error::BadUrl("a bad host".into()))?;
    let mut tls = ClientConnection::new(Arc::new(config), name).map_err(|e| Error::Connect(e.to_string()))?;
    while tls.is_handshaking() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        sock.set_read_timeout(Some(left))
            .and_then(|()| sock.set_write_timeout(Some(left)))
            .map_err(|e| Error::Connect(e.to_string()))?;
        if let Err(e) = tls.complete_io(&mut sock) {
            return Err(match io_error(e, deadline) {
                Error::Timeout => Error::Timeout,
                Error::Protocol(why) | Error::Connect(why) => Error::Connect(why),
                other => other,
            });
        }
    }
    Ok(Conn { tls: StreamOwned::new(tls, sock), deadline })
}

/// A header value as sent: nothing that could end the line.
fn clean(v: &str) -> Option<&str> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 1024 && !v.contains(['\r', '\n', '\0'])).then_some(v)
}

/// The request's text: a GET, or with `post` a POST whose body is those form
/// values.
fn request(url: &Url, req: &Request, post: Option<&str>, conditional: bool, policy: &Policy) -> String {
    let host = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
    let host = if url.port == 443 { host } else { format!("{host}:{}", url.port) };
    let method = if post.is_some() { "POST" } else { "GET" };
    let mut s = format!("{method} {} HTTP/1.1\r\nHost: {host}\r\n", url.target);
    if let Some(ua) = clean(&policy.user_agent) {
        s += &format!("User-Agent: {ua}\r\n");
    }
    let accept = req.accept.as_deref().and_then(clean).unwrap_or("*/*");
    s += &format!("Accept: {accept}\r\nAccept-Encoding: gzip\r\nConnection: close\r\n");
    if conditional {
        if let Some(etag) = req.etag.as_deref().and_then(clean) {
            s += &format!("If-None-Match: {etag}\r\n");
        }
        if let Some(date) = req.last_modified.as_deref().and_then(clean) {
            s += &format!("If-Modified-Since: {date}\r\n");
        }
    }
    match post {
        Some(body) => {
            s += &format!(
                "Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            s + body
        }
        None => s + "\r\n",
    }
}

/// One line, without its line ending, of at most `max` bytes.
fn line(r: &mut impl BufRead, max: usize, deadline: Instant) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    loop {
        let buf = r.fill_buf().map_err(|e| io_error(e, deadline))?;
        if buf.is_empty() {
            return Err(Error::Protocol("the connection closed early".into()));
        }
        let (take, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        if out.len() + take > max {
            return Err(Error::TooBig);
        }
        out.extend_from_slice(&buf[..take]);
        r.consume(take);
        if done {
            out.pop();
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(out);
        }
    }
}

/// The status line and headers.
fn head(r: &mut impl BufRead, max: usize, deadline: Instant) -> Result<(u16, Vec<(String, String)>), Error> {
    let mut budget = max;
    let mut next = |r: &mut _| -> Result<String, Error> {
        let l = line(r, budget, deadline)?;
        budget = budget.saturating_sub(l.len() + 2);
        Ok(String::from_utf8_lossy(&l).into_owned())
    };
    let status_line = next(r)?;
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") || code.len() != 3 {
        return Err(Error::Protocol("not an HTTP/1 response".into()));
    }
    let status = code.parse::<u16>().map_err(|_| Error::Protocol("a bad status".into()))?;
    let mut headers = Vec::new();
    loop {
        let l = next(r)?;
        if l.is_empty() {
            return Ok((status, headers));
        }
        let Some((name, value)) = l.split_once(':') else {
            return Err(Error::Protocol("a header without a colon".into()));
        };
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
}

fn body(r: &mut impl BufRead, raw: &Raw, max: usize, deadline: Instant) -> Result<Vec<u8>, Error> {
    let chunked = raw.header("transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked"));
    if chunked {
        return dechunk(r, max, deadline);
    }
    if let Some(len) = raw.header("content-length") {
        let len = len.parse::<u64>().map_err(|_| Error::Protocol("a bad Content-Length".into()))?;
        if len > max as u64 {
            return Err(Error::TooBig);
        }
        let mut out = Vec::with_capacity(len as usize);
        r.take(len).read_to_end(&mut out).map_err(|e| io_error(e, deadline))?;
        if (out.len() as u64) < len {
            return Err(Error::Protocol("the body was cut short".into()));
        }
        return Ok(out);
    }
    // Until the server closes. Some close without TLS's close_notify, which
    // reads as an unexpected end: that's the end of the body too.
    let mut out = Vec::new();
    match r.take(max as u64 + 1).read_to_end(&mut out) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
        Err(e) => return Err(io_error(e, deadline)),
    }
    if out.len() > max {
        return Err(Error::TooBig);
    }
    Ok(out)
}

fn dechunk(r: &mut impl BufRead, max: usize, deadline: Instant) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    loop {
        let l = line(r, MAX_LINE, deadline)?;
        let l = String::from_utf8_lossy(&l);
        let size = l.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size, 16).map_err(|_| Error::Protocol("a bad chunk size".into()))?;
        if size == 0 {
            // Trailers, up to the blank line.
            let mut budget = 16 * MAX_LINE;
            loop {
                let t = line(r, MAX_LINE, deadline)?;
                if t.is_empty() {
                    return Ok(out);
                }
                budget = budget.checked_sub(t.len()).ok_or(Error::TooBig)?;
            }
        }
        if size > max - out.len() {
            return Err(Error::TooBig);
        }
        let start = out.len();
        r.take(size as u64).read_to_end(&mut out).map_err(|e| io_error(e, deadline))?;
        if out.len() - start < size {
            return Err(Error::Protocol("a chunk was cut short".into()));
        }
        if !line(r, 2, deadline)?.is_empty() {
            return Err(Error::Protocol("a chunk without its line ending".into()));
        }
    }
}

/// `body` un-gzipped, if it's at most `max` bytes once it is.
fn gunzip(body: &[u8], max: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(body)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| Error::Protocol(format!("bad gzip: {e}")))?;
    if out.len() > max {
        return Err(Error::TooBig);
    }
    Ok(out)
}

fn io_error(e: io::Error, deadline: Instant) -> Error {
    if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) || Instant::now() >= deadline {
        Error::Timeout
    } else if e.kind() == io::ErrorKind::InvalidData {
        Error::Connect(e.to_string())
    } else {
        Error::Protocol(e.to_string())
    }
}

/// A body's reader that tells a [`Reporter`] how much of it has come.
struct Counted<'a, 'b, R> {
    inner: R,
    done: u64,
    total: Option<u64>,
    reporter: &'a mut Reporter<&'b mut dyn FnMut(Progress)>,
}

impl<R> Counted<'_, '_, R> {
    fn add(&mut self, n: usize) {
        if n > 0 {
            self.done += n as u64;
            self.reporter.tell(Progress::bytes(self.done, self.total));
        }
    }

    /// The body has all come.
    fn end(&mut self) {
        self.reporter.end(Progress::bytes(self.done, self.total));
    }
}

impl<R: Read> Read for Counted<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.add(n);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Counted<'_, '_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
        self.add(amt);
    }
}
