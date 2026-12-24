//! The lending computer's end, on a socket that blocks: a [`Client`] connects and then
//! splits into a [`Speaker`] and a [`Listener`], for a thread each.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Error, Handshake, Identity, Link, Peer, Reply, SILENCE, messages};

/// How long connecting, and each step of the handshake, may take.
const PATIENCE: Duration = Duration::from_secs(5);

/// The half that sends. Clones share the connection.
#[derive(Clone)]
pub struct Speaker {
    link: Arc<Mutex<Link>>,
    socket: Arc<TcpStream>,
}

/// The half that hears.
pub struct Listener {
    link: Arc<Mutex<Link>>,
    socket: Arc<TcpStream>,
}

/// Connect to the computer listening at `to`, as `me`, called `name`. An error of kind
/// `PermissionDenied` says it's not one of this vault's computers, or it hung up on
/// this one for that.
pub fn connect(
    to: SocketAddr,
    me: &Identity,
    shared: &[u8; 32],
    name: &str,
) -> io::Result<(Speaker, Listener, Peer)> {
    let mut socket = TcpStream::connect_timeout(&to, PATIENCE)?;
    // A mouse's moves are small and mustn't wait to be sent together.
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(PATIENCE))?;
    socket.set_write_timeout(Some(PATIENCE))?;
    let mut shake = Handshake::lend(me, shared, name);
    write_frame(&mut socket, &shake.write().map_err(refused)?)?;
    let answer = read_frame(&mut socket).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset => refused(Error::Sealed),
        _ => e,
    })?;
    shake.read(&answer).map_err(refused)?;
    write_frame(&mut socket, &shake.write().map_err(refused)?)?;
    let (link, peer) = shake.finish().map_err(refused)?;
    socket.set_read_timeout(Some(SILENCE))?;
    let (link, socket) = (Arc::new(Mutex::new(link)), Arc::new(socket));
    Ok((Speaker { link: link.clone(), socket: socket.clone() }, Listener { link, socket }, peer))
}

fn refused(e: Error) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, e)
}

impl Speaker {
    /// Send a [`crate::Request`], or once it said it's here for that, a
    /// [`crate::messages::Request`].
    pub fn send(&self, request: &impl Serialize) -> io::Result<()> {
        // Held while writing, so frames go out in the order they were sealed.
        let mut link = self.link.lock().unwrap();
        let frame = link.seal(request).map_err(io::Error::other)?;
        write_frame(&mut &*self.socket, &frame)
    }

    /// Hang up, which ends the [`Listener`] too.
    pub fn close(&self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
    }
}

impl Listener {
    /// The next thing the other computer says. Fails once it's gone, or silent for
    /// [`SILENCE`]: send [`crate::Request::Ping`] so that it isn't.
    pub fn hear(&mut self) -> io::Result<Reply> {
        self.hear_any()
    }

    /// [`Listener::hear`], for a connection that's here for messages.
    pub fn hear_messages(&mut self) -> io::Result<messages::Reply> {
        self.hear_any()
    }

    /// Have it wait this long rather than [`SILENCE`], for an answer that takes work.
    pub fn wait_up_to(&self, time: Duration) -> io::Result<()> {
        self.socket.set_read_timeout(Some(time))
    }

    fn hear_any<T: DeserializeOwned>(&mut self) -> io::Result<T> {
        let frame = read_frame(&mut &*self.socket)?;
        self.link.lock().unwrap().open(&frame).map_err(io::Error::other)
    }
}

pub fn write_frame(to: &mut impl Write, frame: &[u8]) -> io::Result<()> {
    let len = u16::try_from(frame.len()).map_err(io::Error::other)?;
    let mut out = Vec::with_capacity(2 + frame.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(frame);
    to.write_all(&out)
}

pub fn read_frame(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 2];
    from.read_exact(&mut len)?;
    let mut frame = vec![0; u16::from_be_bytes(len).into()];
    from.read_exact(&mut frame)?;
    Ok(frame)
}
