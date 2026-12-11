//! The memory server's MCP sessions: rmcp's [`LocalSessionManager`], with
//! idle sessions closed here rather than by rmcp's own `keep_alive`.
//!
//! A session is closed once it has had no request for [`SESSION_IDLE`] and
//! no stream open: a call in flight keeps its answer's stream open, and a
//! client whose connection dropped has none, since the HTTP server drops a
//! stream whose connection it can no longer write to. Closing it here
//! removes it from rmcp's list at once, so the next request in it is
//! refused with 404, as for any unknown session.

use futures_core::Stream;
use rmcp::{
    model::{ClientJsonRpcMessage, ServerJsonRpcMessage},
    transport::streamable_http_server::{
        RestoreOutcome, SessionId, SessionManager,
        session::{
            EventStore, ServerSseMessage,
            local::{LocalSessionManager, LocalSessionManagerError},
        },
    },
};
use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError, Weak},
    task::{Context, Poll},
    time::{Duration, Instant},
};
#[cfg(debug_assertions)]
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

/// How long a session may go with no request and no stream open before it
/// is closed: rmcp's own default for an idle session. A session with no
/// stream is one whose client has stopped asking and listening; 5 minutes
/// is far past any pause between an agent's calls, and short enough that
/// sessions clients left without closing don't pile up.
const SESSION_IDLE: Duration = Duration::from_secs(300);

/// How often idle sessions are looked for. Short against [`SESSION_IDLE`],
/// so a session is closed at most this long after it became idle; each
/// look is one pass over the open sessions under a lock.
const REAP_EVERY: Duration = Duration::from_secs(10);

/// [`SESSION_IDLE`], which debug builds take in milliseconds from
/// `USER_MEMORY_SESSION_IDLE_MS` so tests can see a session closed without
/// waiting minutes.
fn session_idle() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("USER_MEMORY_SESSION_IDLE_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    SESSION_IDLE
}

/// Names the file a debug build's session clock reads (see [`Clock::File`]).
#[cfg(debug_assertions)]
const TEST_CLOCK: &str = "USER_MEMORY_TEST_SESSION_CLOCK";

/// How often a debug build's sweep reads a test's clock for a new time:
/// often enough that a test which sets one waits no time it would notice.
#[cfg(debug_assertions)]
const TEST_CLOCK_POLL: Duration = Duration::from_millis(10);

/// The time sessions are measured in, since the manager started.
enum Clock {
    /// The real one, which every build a user runs has.
    Real(Instant),
    /// A debug build's clock, read from the file [`TEST_CLOCK`] names: the
    /// milliseconds a test last wrote there, as one line. It exists only to
    /// order a test's steps against the sweep, which runs each time the time
    /// changes and then writes the time and the open streams' count to the
    /// file beside it, `.swept` added. Expiry, streams and the sweep itself
    /// are the same code on either clock.
    #[cfg(debug_assertions)]
    File { path: PathBuf, last: AtomicU64 },
}

impl Clock {
    fn start() -> Self {
        #[cfg(debug_assertions)]
        if let Some(path) = std::env::var_os(TEST_CLOCK) {
            return Self::File {
                path: path.into(),
                last: AtomicU64::new(0),
            };
        }
        Self::Real(Instant::now())
    }

    fn now(&self) -> Duration {
        match self {
            Self::Real(started) => started.elapsed(),
            #[cfg(debug_assertions)]
            Self::File { path, last } => {
                // A time is whole once its line ends; one caught half
                // written leaves the last whole one.
                if let Some(ms) = std::fs::read_to_string(path)
                    .ok()
                    .and_then(|text| text.strip_suffix('\n')?.parse().ok())
                {
                    last.fetch_max(ms, Ordering::Relaxed);
                }
                Duration::from_millis(last.load(Ordering::Relaxed))
            }
        }
    }

    /// How often the sweep looks: `every` on the real clock; on a test's,
    /// often, sweeping only when the time has changed ([`Clock::due`]).
    fn look_every(&self, every: Duration) -> Duration {
        match self {
            Self::Real(_) => every,
            #[cfg(debug_assertions)]
            Self::File { .. } => TEST_CLOCK_POLL,
        }
    }

    /// Whether a look at `now` sweeps, the last sweep having been at
    /// `swept`: always on the real clock.
    fn due(&self, now: Duration, swept: Option<Duration>) -> bool {
        match self {
            Self::Real(_) => {
                let _ = (now, swept);
                true
            }
            #[cfg(debug_assertions)]
            Self::File { .. } => swept != Some(now),
        }
    }

    /// Tells a test that the sweep at `now` is done, with `open` streams
    /// open across the sessions.
    #[cfg(debug_assertions)]
    fn swept(&self, now: Duration, open: usize) {
        if let Self::File { path, .. } = self {
            let mut done = path.clone().into_os_string();
            done.push(".swept");
            let _ = std::fs::write(done, format!("{} {open}\n", now.as_millis()));
        }
    }
}

/// What a session has done: when it last made a request or let go of a
/// stream, on the manager's [`Clock`], and how many of its streams are open.
struct Activity {
    last: Duration,
    open: usize,
}

impl Activity {
    fn new(now: Duration) -> Self {
        Self { last: now, open: 0 }
    }
}

type Activities = Arc<Mutex<HashMap<SessionId, Activity>>>;

fn lock(activities: &Activities) -> std::sync::MutexGuard<'_, HashMap<SessionId, Activity>> {
    activities.lock().unwrap_or_else(PoisonError::into_inner)
}

/// rmcp's [`LocalSessionManager`] with its idle timer off, closing a
/// session once it has had no request for [`SESSION_IDLE`] and no stream
/// open.
pub(super) struct Sessions {
    inner: LocalSessionManager,
    activities: Activities,
    clock: Arc<Clock>,
    idle: Duration,
}

impl Sessions {
    /// The session manager, with its task that closes idle sessions, which
    /// ends once the manager is dropped.
    pub(super) fn start() -> Arc<Self> {
        Self::start_with(session_idle(), Clock::start())
    }

    /// [`Sessions::start`], closing sessions idle for `idle` on `clock`.
    fn start_with(idle: Duration, clock: Clock) -> Arc<Self> {
        let mut inner = LocalSessionManager::default();
        // rmcp's own idle close keeps sessions with a call in flight or a
        // stream open (rust-sdk#1509, fixed by rust-sdk#1535 and
        // rust-sdk#1598), but one it closes with a call in flight stays in
        // its list while serve drains the call, up to 5 s, answering 500
        // instead of 404 (rust-sdk#1636). The test
        // `rmcp_answers_a_session_closed_mid_call_with_500` fails once an
        // rmcp release removes such a session at once.
        inner.session_config.keep_alive = None;
        let sessions = Arc::new(Self {
            inner,
            activities: Arc::default(),
            clock: Arc::new(clock),
            idle,
        });
        let every = sessions.clock.look_every(REAP_EVERY.min(sessions.idle / 4));
        let weak: Weak<Self> = Arc::downgrade(&sessions);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            let mut swept = None;
            loop {
                tick.tick().await;
                let Some(sessions) = weak.upgrade() else {
                    break;
                };
                let now = sessions.clock.now();
                if !sessions.clock.due(now, swept) {
                    continue;
                }
                sessions.close_idle(now).await;
                swept = Some(now);
                #[cfg(debug_assertions)]
                {
                    let open = lock(&sessions.activities).values().map(|a| a.open).sum();
                    sessions.clock.swept(now, open);
                }
            }
        });
        sessions
    }

    /// Notes a request in session `id`, if it is one this manager keeps.
    fn requested(&self, id: &SessionId) {
        let now = self.clock.now();
        if let Some(activity) = lock(&self.activities).get_mut(id) {
            activity.last = now;
        }
    }

    /// `stream`, counted as open in session `id` until it is dropped.
    fn counted<S>(&self, id: &SessionId, stream: S) -> Counted<S> {
        if let Some(activity) = lock(&self.activities).get_mut(id) {
            activity.open += 1;
        }
        Counted {
            stream: Box::pin(stream),
            _open: Open {
                activities: Arc::clone(&self.activities),
                clock: Arc::clone(&self.clock),
                id: id.clone(),
            },
        }
    }

    /// Closes every session with no stream open and no request for
    /// [`SESSION_IDLE`] by `now`.
    async fn close_idle(&self, now: Duration) {
        let idle: Vec<SessionId> = lock(&self.activities)
            .iter()
            .filter(|(_, activity)| {
                activity.open == 0 && now.saturating_sub(activity.last) >= self.idle
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in idle {
            lock(&self.activities).remove(&id);
            // A session that ended on its own is already gone.
            let _ = self.inner.close_session(&id).await;
        }
    }
}

/// Counts a stream as open while it lives; once it is dropped, the
/// session's idle time starts again from then.
struct Open {
    activities: Activities,
    clock: Arc<Clock>,
    id: SessionId,
}

impl Drop for Open {
    fn drop(&mut self) {
        let now = self.clock.now();
        if let Some(activity) = lock(&self.activities).get_mut(&self.id) {
            activity.open = activity.open.saturating_sub(1);
            activity.last = now;
        }
    }
}

/// A session's stream, counted as open while it lives.
struct Counted<S> {
    stream: Pin<Box<S>>,
    _open: Open,
}

impl<S: Stream> Stream for Counted<S> {
    type Item = S::Item;
    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<S::Item>> {
        self.stream.as_mut().poll_next(context)
    }
}

impl SessionManager for Sessions {
    type Error = LocalSessionManagerError;
    type Transport = <LocalSessionManager as SessionManager>::Transport;

    async fn create_session(&self) -> Result<(SessionId, Self::Transport), Self::Error> {
        let (id, transport) = self.inner.create_session().await?;
        lock(&self.activities).insert(id.clone(), Activity::new(self.clock.now()));
        Ok((id, transport))
    }

    async fn initialize_session(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<ServerJsonRpcMessage, Self::Error> {
        self.requested(id);
        self.inner.initialize_session(id, message).await
    }

    async fn has_session(&self, id: &SessionId) -> Result<bool, Self::Error> {
        self.inner.has_session(id).await
    }

    async fn close_session(&self, id: &SessionId) -> Result<(), Self::Error> {
        lock(&self.activities).remove(id);
        self.inner.close_session(id).await
    }

    async fn create_stream(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        self.requested(id);
        let stream = self.inner.create_stream(id, message).await?;
        Ok(self.counted(id, stream))
    }

    async fn accept_message(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<(), Self::Error> {
        self.requested(id);
        self.inner.accept_message(id, message).await
    }

    async fn create_standalone_stream(
        &self,
        id: &SessionId,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        self.requested(id);
        let stream = self.inner.create_standalone_stream(id).await?;
        Ok(self.counted(id, stream))
    }

    async fn resume(
        &self,
        id: &SessionId,
        last_event_id: String,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        self.requested(id);
        let stream = self.inner.resume(id, last_event_id).await?;
        Ok(self.counted(id, stream))
    }

    async fn restore_session(
        &self,
        id: SessionId,
    ) -> Result<RestoreOutcome<Self::Transport>, Self::Error> {
        let restored = self.inner.restore_session(id.clone()).await?;
        if matches!(restored, RestoreOutcome::Restored(_)) {
            lock(&self.activities).insert(id, Activity::new(self.clock.now()));
        }
        Ok(restored)
    }

    fn event_store(&self) -> Option<Arc<dyn EventStore>> {
        self.inner.event_store()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The idle bound these tests give their sessions.
    const IDLE: Duration = Duration::from_millis(100);

    // Sessions opened and left are dropped from both lists, this
    // manager's and rmcp's, so neither grows.
    #[tokio::test]
    async fn abandoned_sessions_leave_nothing_behind() {
        let sessions = Sessions::start_with(IDLE, Clock::Real(Instant::now()));
        for _ in 0..5 {
            sessions.create_session().await.unwrap();
        }
        assert_eq!(lock(&sessions.activities).len(), 5);
        assert_eq!(sessions.inner.sessions.read().await.len(), 5);
        tokio::time::sleep(IDLE * 4).await;
        assert!(lock(&sessions.activities).is_empty());
        assert!(sessions.inner.sessions.read().await.is_empty());
    }

    /// rmcp's own idle bound in [`rmcp_answers_a_session_closed_mid_call_with_500`]:
    /// short, so rmcp closes the session early in the test.
    const PROBE_IDLE: Duration = Duration::from_millis(500);

    /// When the probe asks after its client dropped the call: past
    /// [`PROBE_IDLE`], with room for a loaded runner to see the drop, and
    /// well inside the 5 s rmcp's serve takes to drain the call.
    const PROBE_ASKS_AFTER: Duration = Duration::from_secs(2);

    /// How long the probe's call runs: far past the probe.
    const PROBE_CALL: Duration = Duration::from_secs(60);

    /// A server whose `tools/list` runs [`PROBE_CALL`].
    struct SlowList;

    impl rmcp::ServerHandler for SlowList {
        async fn list_tools(
            &self,
            _: Option<rmcp::model::PaginatedRequestParams>,
            _: rmcp::service::RequestContext<rmcp::RoleServer>,
        ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
            tokio::time::sleep(PROBE_CALL).await;
            Ok(rmcp::model::ListToolsResult::default())
        }
    }

    /// Sends `body` to `address`'s /mcp, in `session` if given, and reads
    /// until `until` is in what came back; the connection and what it read.
    async fn post(
        address: std::net::SocketAddr,
        session: Option<&str>,
        body: &str,
        until: &str,
    ) -> (tokio::net::TcpStream, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
        let session = session
            .map(|id| format!("Mcp-Session-Id: {id}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\nMCP-Protocol-Version: 2025-06-18\r\n{session}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut seen = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&seen).contains(until) {
            let read = socket.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            seen.extend_from_slice(&chunk[..read]);
        }
        (socket, String::from_utf8_lossy(&seen).into_owned())
    }

    // Why the server closes idle sessions itself rather than with rmcp's
    // `keep_alive`: rmcp closes a session whose client dropped a call
    // still running, but keeps it in its list while serve drains the call,
    // up to 5 s, and answers a request in it with 500 rather than 404
    // (rust-sdk#1636). This fails once an rmcp release fixes that; the
    // switch to rmcp's `keep_alive` is then #368.
    #[tokio::test]
    async fn rmcp_answers_a_session_closed_mid_call_with_500() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut sessions = LocalSessionManager::default();
        sessions.session_config.keep_alive = Some(PROBE_IDLE);
        let service = rmcp::transport::streamable_http_server::StreamableHttpService::new(
            || Ok(SlowList),
            Arc::new(sessions),
            rmcp::transport::streamable_http_server::StreamableHttpServerConfig::default()
                .with_allowed_hosts([address.to_string()]),
        );
        let router = axum::Router::new().nest_service("/mcp", service);
        tokio::spawn(async move { axum::serve(listener, router).await });

        let (_, opened) = post(address, None, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}"#, "\"id\":1").await;
        let session = opened
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("mcp-session-id")
                    .then(|| value.trim().to_owned())
            })
            .unwrap_or_else(|| panic!("no session: {opened}"));
        post(
            address,
            Some(&session),
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\r\n\r\n",
        )
        .await;
        let (call, _) = post(
            address,
            Some(&session),
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\r\n\r\n",
        )
        .await;
        drop(call);

        tokio::time::sleep(PROBE_ASKS_AFTER).await;
        let (_, answer) = post(
            address,
            Some(&session),
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
            "\u{0}",
        )
        .await;
        assert!(
            answer.starts_with("HTTP/1.1 500") && answer.contains("Session service terminated"),
            "rmcp may now remove a session closed mid-call at once; if it \
             answers 404, its keep_alive can replace this module's reaper (#368): {answer}"
        );
    }
}
