//! The server's connections close without unread bytes (#226, #331). A
//! refusal answers before the request's body is read: a 401 at the token
//! gate, a 403 to a read-only token, a 413 from the declared length. Closing
//! a socket that still holds unread bytes, or one they are still arriving
//! on, makes the system send a reset, which can reach the client before the
//! answer does, so the client sees a connection error instead of the
//! refusal. Each connection's close is therefore a lingering one: once the
//! answer is written, the server stops writing, then reads and drops what
//! the client still sends, until the client closes or [`LINGER`] passes.
//! It is done once here, for every route, so no handler has to read a body
//! it refuses.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    time::Sleep,
};

/// The longest a closing connection reads what its client still sends: a
/// client sends its body at once, so on a LAN even the largest a route
/// takes, an import's 128 MiB, arrives well within it, while a caller that
/// keeps sending, with a token or without, holds a connection no longer.
/// The same as the token gate's read of a refused body before #331.
const LINGER: Duration = Duration::from_secs(2);

/// Bytes read at a time from a closing connection, and dropped: one read
/// takes what a socket's receive buffer holds.
const DISCARD_BYTES: usize = 64 * 1024;

/// The server's listener: its connections close as [`Lingering`] ones.
pub(super) struct Listener(pub(super) TcpListener);

impl axum::serve::Listener for Listener {
    type Io = Lingering;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, address) = axum::serve::Listener::accept(&mut self.0).await;
        (
            Lingering {
                stream,
                closing: None,
            },
            address,
        )
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

/// A connection whose shutdown, which hyper calls once a connection is
/// done, lingers: it ends the writing side, then reads and drops what
/// arrives until the client closes, the read fails or [`LINGER`] passes.
pub(super) struct Lingering {
    stream: TcpStream,
    /// When the lingering read gives up; set once the writing side ended.
    closing: Option<Pin<Box<Sleep>>>,
}

impl AsyncRead for Lingering {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Lingering {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if this.closing.is_none() {
            ready!(Pin::new(&mut this.stream).poll_shutdown(cx))?;
            this.closing = Some(Box::pin(tokio::time::sleep(LINGER)));
        }
        let mut dropped = [0u8; DISCARD_BYTES];
        loop {
            if let Some(closing) = this.closing.as_mut()
                && closing.as_mut().poll(cx).is_ready()
            {
                return Poll::Ready(Ok(()));
            }
            let mut read = ReadBuf::new(&mut dropped);
            match Pin::new(&mut this.stream).poll_read(cx, &mut read) {
                // A read that fails ends the linger as the client's close
                // does: there is nothing left to read on the connection.
                Poll::Ready(Ok(())) if !read.filled().is_empty() => {}
                Poll::Ready(_) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}
