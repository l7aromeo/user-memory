//! The question a call would ask on a memory server's store: `POST
//! /question` answers the pre-tool hook, which puts it in the app's own
//! permission prompt before the call runs ([`crate::asking::ahead`]). Only
//! the hook calls it, and it changes nothing.

use super::Connection;
use crate::memory::{Question, Write, budget, until::Zone};
use anyhow::Result;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Extension, State},
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// The route's name, beside `/delivery`.
const ROUTE: &str = "question";

/// Largest body: a call with the longest memory the store takes fits. The
/// proxy example in docs/server.md allows as much. A larger call asks for
/// itself.
const REQUEST_BYTES: usize = 256 * 1024;

/// Makes a debug build's server leave the route out, as a server released
/// before it answers: 404.
#[cfg(debug_assertions)]
const NO_ROUTE: &str = "USER_MEMORY_TEST_NO_QUESTION_ROUTE";

/// A call as the app would send it.
#[derive(Deserialize, Serialize)]
struct Asked {
    tool: String,
    arguments: Value,
}

#[derive(Deserialize, Serialize)]
struct Answer {
    /// None when the call asks nothing, or would be refused.
    question: Option<Question>,
}

/// The question route over the store `db`, behind the host checks of the
/// other transfers.
pub(super) fn routes(db: PathBuf, allowed: super::transfer::Allowed) -> Router {
    #[cfg(debug_assertions)]
    if std::env::var_os(NO_ROUTE).is_some() {
        return Router::new();
    }
    Router::new()
        .route(&format!("/{ROUTE}"), post(serve))
        .with_state(db)
        .layer(DefaultBodyLimit::max(REQUEST_BYTES))
        .layer(middleware::from_fn_with_state(
            allowed,
            super::transfer::admit,
        ))
}

/// Answers one call's question. A read-only token's call is refused before
/// it asks, so it has none.
async fn serve(
    State(db): State<PathBuf>,
    Extension(access): Extension<super::gate::Access>,
    Json(asked): Json<Asked>,
) -> Response {
    let write = (access.scope == crate::registry::Scope::Write)
        .then(|| Write::of(&asked.tool, &asked.arguments))
        .flatten();
    let Some(write) = write else {
        return Json(Answer { question: None }).into_response();
    };
    let deadline = std::time::Instant::now() + crate::session::ASK_LIMIT;
    let found = tokio::task::spawn_blocking(move || {
        budget::until(Some(deadline), || write.question(&db, Zone::Hosted))
    })
    .await;
    match found {
        Ok(Ok(question)) => Json(Answer { question }).into_response(),
        // The call itself says what is wrong.
        Ok(Err(_)) => Json(Answer { question: None }).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The memory server could not check this call",
        )
            .into_response(),
    }
}

impl Connection {
    /// The question the call of `tool` with `arguments` would ask on this
    /// server; none from a server without the route.
    pub(crate) async fn question(&self, tool: &str, arguments: &Value) -> Result<Option<Question>> {
        let mut arguments = arguments.clone();
        // As the bridge sends it.
        super::local_day(tool, &mut arguments);
        let asked = Asked {
            tool: tool.to_owned(),
            arguments,
        };
        let response = self
            .send(ROUTE, "application/json", serde_json::to_vec(&asked)?)
            .await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        Ok(response.json::<Answer>().await?.question)
    }
}
