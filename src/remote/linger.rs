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
//! it refuses. A server that is stopping lingers no more: a client that
//! keeps an idle connection without reading its end, as a proxy's pool may,
//! would otherwise hold the stop for [`LINGER`].
//!
//! A response to a request whose body is left unread also says
//! `Connection: close` ([`close_unread`]). hyper decides whether to keep a
//! connection when it writes the response head, and it may not yet have
//! seen that the handler dropped the body: the answer then goes out as
//! keep-alive, the client pools the connection once its body is sent, and
//! its next request on it finds the server closed.

use axum::{
    body::{Body, Bytes, HttpBody},
    extract::Request,
    http::{HeaderValue, header},
    middleware::Next,
    response::Response,
};
use http_body::{Frame, SizeHint};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::watch,
};

/// The longest a closing connection reads what its client still sends: a
/// client sends its body at once, so on a LAN even the largest a route
/// takes, an import's 128 MiB, arrives well within it, while a caller that
/// keeps sending, with a token or without, holds a connection no longer.
/// The same as the token gate's read of a refused body before #331.
const LINGER: Duration = Duration::from_secs(2);

/// Bytes read at a time from a closing connection, and dropped: the read
/// loops until the socket has nothing more, so the size only sets how many
/// reads that takes, and 8 KiB on the stack costs a poll little.
const DISCARD_BYTES: usize = 8 * 1024;

/// The server's listener: its connections close as [`Lingering`] ones,
/// until `stopping` turns true.
pub(super) struct Listener {
    pub(super) listener: TcpListener,
    pub(super) stopping: watch::Receiver<bool>,
}

impl axum::serve::Listener for Listener {
    type Io = Lingering;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, address) = axum::serve::Listener::accept(&mut self.listener).await;
        (
            Lingering {
                stream,
                stopping: self.stopping.clone(),
                closing: None,
            },
            address,
        )
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}

/// A connection whose shutdown, which hyper calls once a connection is
/// done, lingers: it ends the writing side, then reads and drops what
/// arrives until the client closes, the read fails, [`LINGER`] passes or
/// the server is stopping.
pub(super) struct Lingering {
    stream: TcpStream,
    stopping: watch::Receiver<bool>,
    /// Ends when the lingering read gives up; set once the writing side
    /// ended.
    closing: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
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
            let mut stopping = this.stopping.clone();
            this.closing = Some(Box::pin(async move {
                tokio::select! {
                    () = tokio::time::sleep(LINGER) => {}
                    // A dropped sender is a server gone: stop too.
                    _ = stopping.wait_for(|stopping| *stopping) => {}
                }
            }));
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

/// Says `Connection: close` on the response to a request whose body the
/// server did not read to its end, such as a refusal from its headers, so
/// the client opens a new connection for its next request rather than
/// reusing one the server closes (RFC 9112, section 9.6).
pub(super) async fn close_unread(request: Request, next: Next) -> Response {
    let read = Arc::new(AtomicBool::new(request.body().is_end_stream()));
    let request = request.map(|body| {
        Body::new(Tracked {
            body,
            read: Arc::clone(&read),
        })
    });
    let mut response = next.run(request).await;
    if !read.load(Ordering::Acquire) {
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

/// A request's body that marks `read` once it has been read to its end.
struct Tracked {
    body: Body,
    read: Arc<AtomicBool>,
}

impl HttpBody for Tracked {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.body).poll_frame(cx);
        if matches!(polled, Poll::Ready(None)) || self.body.is_end_stream() {
            self.read.store(true, Ordering::Release);
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}
