// HomeKit TCP transport for the pinned hap crate. Hyper owns the socket.
// Keep one record in each direction and let a slow socket backpressure Hyper.
use aead::{generic_array::GenericArray, AeadInPlace, NewAead};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};
use futures::channel::oneshot;
use std::{
    io::{self, ErrorKind, IoSlice},
    pin::Pin,
    sync::{Arc, RwLock},
    task::{ready, Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
};
use uuid::Uuid;

const CHUNK: usize = 1024;
const TAG: usize = 16;
const RECORD: usize = 2 + CHUNK + TAG;
const EVENTS: usize = 16;
const MAX_EVENT: usize = 4096;

pub struct Session {
    pub controller_id: Uuid,
    pub shared_secret: [u8; 32],
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid HomeKit record")
}

struct Direction {
    cipher: ChaCha20Poly1305,
    sequence: u64,
    buf: [u8; RECORD],
    start: usize,
    end: usize,
}

impl Direction {
    fn new(secret: &[u8; 32], info: &[u8]) -> io::Result<Self> {
        let key =
            super::hkdf_extract_and_expand(b"Control-Salt", secret, info).map_err(|_| invalid())?;
        Ok(Self {
            cipher: ChaCha20Poly1305::new(GenericArray::from_slice(&key)),
            sequence: 0,
            buf: [0; RECORD],
            start: 0,
            end: 0,
        })
    }

    fn nonce(&mut self) -> io::Result<Nonce> {
        let mut nonce = Nonce::default();
        nonce[4..].copy_from_slice(&self.sequence.to_le_bytes());
        self.sequence = self.sequence.checked_add(1).ok_or_else(invalid)?;
        Ok(nonce)
    }

    fn seal(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(CHUNK);
        let nonce = self.nonce()?;
        let (header, body) = self.buf.split_at_mut(2);
        header.copy_from_slice(&(n as u16).to_le_bytes());
        body[..n].copy_from_slice(&data[..n]);
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, header, &mut body[..n])
            .map_err(|_| invalid())?;
        body[n..n + TAG].copy_from_slice(&tag);
        self.start = 0;
        self.end = 2 + n + TAG;
        Ok(n)
    }

    fn receive<S: AsyncRead + Unpin>(
        &mut self,
        socket: &mut S,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // start == 0 denotes an incomplete wire record. A verified record
        // starts at offset 2, even if the caller only wants a single byte.
        while self.start == 0 {
            let needed = if self.end < 2 {
                2
            } else {
                let n = u16::from_le_bytes([self.buf[0], self.buf[1]]) as usize;
                if !(1..=CHUNK).contains(&n) {
                    return Poll::Ready(Err(invalid()));
                }
                2 + n + TAG
            };
            if self.end == needed {
                let nonce = self.nonce()?;
                let (header, body) = self.buf[..needed].split_at_mut(2);
                let (data, tag) = body.split_at_mut(needed - 2 - TAG);
                self.cipher
                    .decrypt_in_place_detached(&nonce, header, data, Tag::from_slice(tag))
                    .map_err(|_| invalid())?;
                self.start = 2;
                self.end -= TAG;
                break;
            }
            let mut part = ReadBuf::new(&mut self.buf[self.end..needed]);
            ready!(Pin::new(&mut *socket).poll_read(cx, &mut part))?;
            if part.filled().is_empty() {
                return Poll::Ready(if self.end == 0 {
                    Ok(())
                } else {
                    Err(ErrorKind::UnexpectedEof.into())
                });
            }
            self.end += part.filled().len();
        }
        let n = out.remaining().min(self.end - self.start);
        out.put_slice(&self.buf[self.start..self.start + n]);
        self.start += n;
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        Poll::Ready(Ok(()))
    }

    fn drain<S: AsyncWrite + Unpin>(
        &mut self,
        socket: &mut S,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        while self.start < self.end {
            let sent =
                ready!(Pin::new(&mut *socket).poll_write(cx, &self.buf[self.start..self.end]))?;
            if sent == 0 {
                return Poll::Ready(Err(ErrorKind::WriteZero.into()));
            }
            self.start += sent;
        }
        Poll::Ready(Ok(()))
    }
}

struct Secure {
    rx: Direction,
    tx: Direction,
    event: Option<(Vec<u8>, usize)>,
}

pub struct EncryptedStream<S> {
    socket: S,
    session: oneshot::Receiver<Session>,
    pub controller_id: Arc<RwLock<Option<Uuid>>>,
    secure: Option<Box<Secure>>,
    events: mpsc::Receiver<Vec<u8>>,
    writing: bool,
}

impl<S: AsyncWrite + Unpin> EncryptedStream<S> {
    pub fn new(socket: S) -> (Self, mpsc::Sender<Vec<u8>>, oneshot::Sender<Session>) {
        let (send, session) = oneshot::channel();
        let (notify, events) = mpsc::channel(EVENTS);
        (
            Self {
                socket,
                session,
                controller_id: Arc::default(),
                secure: None,
                events,
                writing: false,
            },
            notify,
            send,
        )
    }

    // Only send unsolicited events between HTTP responses. The queue is
    // polled even on an idle connection so notifications wake the reader.
    fn poll_events(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Some(state) = self.secure.as_mut() else {
            return Poll::Ready(Ok(()));
        };
        loop {
            ready!(state.tx.drain(&mut self.socket, cx))?;
            if state.event.is_none() {
                let Poll::Ready(Some(message)) = self.events.poll_recv(cx) else {
                    return Poll::Ready(Ok(()));
                };
                if message.is_empty() || message.len() > MAX_EVENT {
                    return Poll::Ready(Err(invalid()));
                }
                state.event = Some((message, 0));
            }
            if let Some((message, pos)) = &mut state.event {
                *pos += state.tx.seal(&message[*pos..])?;
                if *pos == message.len() {
                    state.event = None;
                }
            }
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for EncryptedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        if !this.writing {
            ready!(this.poll_events(cx))?;
        }
        match &mut this.secure {
            Some(state) => state.rx.receive(&mut this.socket, cx, buf),
            None => Pin::new(&mut this.socket).poll_read(cx, buf),
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for EncryptedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if !this.writing {
            ready!(this.poll_events(cx))?;
        }
        this.writing = true;
        let Some(state) = &mut this.secure else {
            return Pin::new(&mut this.socket).poll_write(cx, data);
        };
        ready!(state.tx.drain(&mut this.socket, cx))?;
        Poll::Ready(state.tx.seal(data))
    }

    // Hyper keeps the body as Bytes instead of flattening a whole JPEG
    // into the reusable HTTP header buffer.
    fn is_write_vectored(&self) -> bool {
        true
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        slices: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match slices.iter().find(|s| !s.is_empty()) {
            Some(slice) => self.poll_write(cx, slice),
            None => Poll::Ready(Ok(0)),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(state) = &mut this.secure {
            ready!(state.tx.drain(&mut this.socket, cx))?;
        }
        ready!(Pin::new(&mut this.socket).poll_flush(cx))?;
        // Pair Verify M4 itself is plaintext. Do not switch on an idle
        // poll_flush or halfway through a short write of the final response.
        if this.writing && this.secure.is_none() {
            if let Ok(Some(session)) = this.session.try_recv() {
                this.secure = Some(Box::new(Secure {
                    rx: Direction::new(&session.shared_secret, b"Control-Write-Encryption-Key")?,
                    tx: Direction::new(&session.shared_secret, b"Control-Read-Encryption-Key")?,
                    event: None,
                }));
                *this.controller_id.write().map_err(|_| invalid())? = Some(session.controller_id);
            }
        }
        this.writing = false;
        this.poll_events(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}
