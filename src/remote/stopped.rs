//! The agents' notes that no longer hold a command, for a memory server's
//! clients (#118, #328): `POST /stopped` answers the ids that
//! [`crate::memory::stopped_holds`] finds in the server's store, which
//! session start keeps in the session's state, as it does from a store on
//! this machine. No agent sees it, and no MCP tool changes.

use super::Connection;
use crate::memory;
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The route's name, beside `/use`.
const ROUTE: &str = "stopped";

/// Largest `POST /stopped` body, refused before it is read: the request is
/// an empty object, so a kilobyte leaves room for fields a later release
/// may add.
pub(crate) const STOPPED_REQUEST_BYTES: usize = 1024;

/// What a request over [`STOPPED_REQUEST_BYTES`] is told.
const TOO_LARGE: &str = "A stopped request is limited to 1 KiB";

/// Makes a debug build's server leave the route out, as a server released
/// before it answers: 404.
#[cfg(debug_assertions)]
const NO_ROUTE: &str = "USER_MEMORY_TEST_NO_STOPPED_ROUTE";

/// What a client asks: nothing yet, as an object so a later release can
/// add to it.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Asked {}

/// The server's answer: the ids of the notes that hold no command.
#[derive(Debug, Default, Deserialize, Serialize)]
pub(crate) struct Stopped {
    pub(crate) stopped: Vec<String>,
}

/// The stopped route over the store `db`, behind the host checks of the
/// other transfers.
pub(super) fn routes(db: PathBuf, allowed: super::transfer::Allowed) -> Router {
    #[cfg(debug_assertions)]
    if std::env::var_os(NO_ROUTE).is_some() {
        return Router::new();
    }
    Router::new()
        .route(&format!("/{ROUTE}"), post(serve))
        .with_state(db)
        .layer(middleware::from_fn_with_state(
            allowed,
            super::transfer::admit,
        ))
}

/// Answers the stopped notes. A read-only token may ask: the answer holds
/// ids only, of memories it can read anyway.
async fn serve(State(db): State<PathBuf>, request: Request) -> Response {
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
    if declared.is_some_and(|length| length > STOPPED_REQUEST_BYTES as u64) {
        return (StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE).into_response();
    }
    let Ok(body) = to_bytes(request.into_body(), STOPPED_REQUEST_BYTES).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE).into_response();
    };
    if let Err(err) = serde_json::from_slice::<Asked>(&body) {
        return (
            StatusCode::BAD_REQUEST,
            format!("Malformed stopped request: {err}"),
        )
            .into_response();
    }
    match tokio::task::spawn_blocking(move || memory::stopped_holds(&db)).await {
        Ok(Ok(stopped)) => Json(Stopped { stopped }).into_response(),
        Ok(Err(_)) | Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The memory server's store can't be read for stopped notes now",
        )
            .into_response(),
    }
}

impl Connection {
    /// The agents' notes that no longer hold a command, from the server;
    /// none when it can't be reached, has no such route (a server released
    /// before it: 404) or doesn't answer, so every note keeps holding.
    pub(crate) async fn stopped(&self) -> Option<Vec<String>> {
        let body = serde_json::to_vec(&Asked {}).ok()?;
        let response = self.send(ROUTE, "application/json", body).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response
            .json::<Stopped>()
            .await
            .ok()
            .map(|answer| answer.stopped)
    }
}
