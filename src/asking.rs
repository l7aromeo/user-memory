//! Puts a question about a rule to the user, through the app that made the
//! call, and runs the call again with their answer.
//!
//! The machine that holds the store asks, whether the app talks to it
//! directly or through the bridge. How depends on the protocol version of
//! the call. From 2026-07-28 on no server sends a request: the call is
//! answered with the question, and the app makes it again with the answer
//! and the question's digest, so nothing is kept here between the two. On
//! older versions the server sends the question and the call stays open.
//!
//! Only an accepted question is a yes, and only to the words it showed
//! ([`Consent`]). An app that cannot ask goes by `user_confirmed`, and so
//! does one that says it can and then answers in the user's place. Where
//! the app asked them for permission before the call, that is their yes
//! ([`ahead`]).

pub mod ahead;

use crate::{
    Reply, blocking,
    memory::{Consent, Outcome, Question},
    synced,
};
use ahead::Ahead;
use rmcp::{
    ErrorData, Peer, RoleServer,
    handler::server::{common::FromContextPart, tool::ToolCallContext},
    model::{
        CallToolResponse, CallToolResult, CancelledNotificationParam, ClientResult, ContentBlock,
        ElicitRequest, ElicitRequestParams, ElicitResult, ElicitationAction, ElicitationSchema,
        InputRequest, InputRequests, InputRequiredResult, InputResponses, PingRequest,
        ProtocolVersion, ServerRequest,
    },
    service::{PeerRequestOptions, RequestContext},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The question's name among a reply's input requests.
const QUESTION: &str = "rule";

/// How long after a call arrives its question stays open on protocol
/// versions where the call waits for the answer. A bridge gives a call up
/// after 150 s (`SERVER_CALL_LIMIT` in src/remote.rs) and tells the agent
/// so, after which a yes would store what the agent was told had failed;
/// 30 s are left for storing it. Codex stops its own limit on a call while
/// a question is open (seen with 0.172.0).
const ANSWER_WAIT: Duration = Duration::from_secs(120);

/// [`ANSWER_WAIT`], which debug builds take in milliseconds from
/// `USER_MEMORY_ANSWER_WAIT_MS`, so a test sees a question expire without
/// waiting minutes.
fn answer_wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("USER_MEMORY_ANSWER_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    ANSWER_WAIT
}

/// An answer that comes back sooner than this is the app's own: nobody has
/// read the question and reached for a button. Where Codex's approval
/// policy is `never`, it answers within milliseconds and shows nothing:
/// a no in its sandbox, and a yes with full access (seen with 0.172.0 and
/// 0.180.0).
const READ_TIME: Duration = Duration::from_millis(300);

/// [`READ_TIME`], which debug builds take in milliseconds from
/// `USER_MEMORY_READ_TIME_MS`, so a test can tell the bridge's measure from
/// the server's.
fn read_time() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("USER_MEMORY_READ_TIME_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    READ_TIME
}

/// How long a memory server waits for the app's answer to a ping, which
/// tells it how long the way is. The user waits for the question meanwhile,
/// so no longer than a slow connection needs.
const WAY_WAIT: Duration = Duration::from_secs(2);

/// The `_meta` key a bridge puts on an answer that came sooner than
/// [`READ_TIME`]. It is on the app's machine, so its measure is exact; the
/// server's own, for an app connected to it directly, has the way there
/// and back in it and takes off what a ping needed.
const UNREAD: &str = "user-memory/unread";

/// The questions a bridge passed on from its server, each with when, by
/// what its answer names: the server's request, or the state that came with
/// a question in a reply.
#[derive(Default)]
pub struct Passed(Vec<(Value, Instant)>);

impl Passed {
    /// Notes `message`, on its way to the app, when it is a question. One
    /// that was open for [`READ_TIME`] needs no watching any more.
    pub fn on(&mut self, message: &Value) {
        self.0.retain(|(_, passed)| passed.elapsed() < read_time());
        let question = if message["method"] == "elicitation/create" {
            &message["id"]
        } else if message["result"]["resultType"] == "input_required" {
            &message["result"]["requestState"]
        } else {
            return;
        };
        self.0.push((question.clone(), Instant::now()));
    }

    /// The answer in `message`, on its way to the server, marked
    /// [`UNREAD`]; `None` for one a person can have given, and for any
    /// other message.
    pub fn unread(&mut self, message: &Value) -> Option<Value> {
        let (question, holder) = match message.get("method") {
            None => (&message["id"], "result"),
            Some(_) => (message["params"].get("requestState")?, "params"),
        };
        let at = self.0.iter().position(|(passed, _)| passed == question)?;
        let (_, passed) = self.0.swap_remove(at);
        if passed.elapsed() >= read_time() {
            return None;
        }
        let mut marked = message.clone();
        let holder = marked[holder].as_object_mut()?;
        let meta = holder.entry("_meta").or_insert_with(|| json!({}));
        meta.as_object_mut()?.insert(UNREAD.to_owned(), json!(true));
        Some(marked)
    }
}

/// What a state says when only a yes to the question may store anything
/// ([`Ahead::FormDecides`]): the hook's note went with the first call.
const FORM_DECIDES: &str = "form";

/// The state that goes to the app with the question of `digest`: the
/// digest, when it was asked, in Unix milliseconds, and whether the form
/// alone decides. It comes back unchanged, so the server that gets the
/// answer, which may be a newer one by then, knows all three.
fn state(digest: &str, form_decides: bool) -> String {
    let last = if form_decides { FORM_DECIDES } else { "" };
    format!("{digest}.{}.{last}", now_ms())
}

/// What [`state`] put together, with how long ago it was. A clock set
/// back since leaves the distance between the two, so neither a small step
/// nor a large one makes an answer look like what it is not.
fn opened(state: &str) -> Option<(&str, Duration, bool)> {
    let mut parts = state.splitn(3, '.');
    let (digest, asked, last) = (parts.next()?, parts.next()?, parts.next()?);
    let ago = now_ms().abs_diff(asked.parse().ok()?);
    Some((digest, Duration::from_millis(ago), last == FORM_DECIDES))
}

fn now_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

/// What a call does, for the words when the user does not say yes.
#[derive(Clone, Copy)]
pub enum Call {
    Record,
    Update,
    /// An `update` that ends a rule by its condition.
    End,
    Forget,
    Import,
}

/// What became of a question.
enum Answer {
    /// Yes to the question with this digest.
    Yes(String),
    No,
    /// The app answered it itself, yes or no, without showing it.
    Unread,
    /// Closed, expired, cancelled or never shown.
    Nobody,
}

impl Answer {
    /// What `action` says of the question of `digest`. A yes or a no that
    /// nobody can have read the question for is the app's own; a cancel says
    /// that nobody is there, however soon it comes.
    fn of(action: &ElicitationAction, digest: String, unread: bool) -> Self {
        match action {
            ElicitationAction::Accept | ElicitationAction::Decline if unread => Self::Unread,
            ElicitationAction::Accept => Self::Yes(digest),
            ElicitationAction::Decline => Self::No,
            _ => Self::Nobody,
        }
    }
}

impl Call {
    /// The field of the reply that says whether the call did its work.
    fn flag(self) -> &'static str {
        match self {
            Self::Record => "stored",
            Self::Update | Self::End => "updated",
            Self::Forget => "deleted",
            Self::Import => "applied",
        }
    }

    /// What the agent reads when the user chose no: each says what holds
    /// now, and none names a way around the question.
    fn declined(self) -> &'static str {
        match self {
            Self::Record => {
                "The user chose not to save this rule. Leave it unless they ask for it again."
            }
            Self::Update => {
                "The user chose not to change this rule. Leave it as it is unless they ask again."
            }
            Self::End => "The user chose not to end this rule. It still holds: keep following it.",
            Self::Forget => {
                "The user chose not to forget this, so nothing was deleted. Leave it unless they ask again."
            }
            Self::Import => {
                "The user chose not to import this, so nothing was imported. Leave it unless they ask again."
            }
        }
    }

    /// What the agent reads when nobody answered.
    fn unanswered(self) -> &'static str {
        match self {
            Self::Record => {
                "Nobody answered, so nothing was saved. Tell the user, and record it when they say yes."
            }
            Self::Update => {
                "Nobody answered, so nothing was changed. Tell the user, and update it when they say yes."
            }
            Self::End => {
                "Nobody answered, so this rule still holds. Keep following it, tell the user what you saw, and end it when they say yes."
            }
            Self::Forget => {
                "Nobody answered, so nothing was deleted. Tell the user, and forget it when they say yes."
            }
            Self::Import => {
                "Nobody answered, so nothing was imported. Tell the user, and import it when they say yes."
            }
        }
    }

    /// What the agent reads when the app shows no question and the call does
    /// not say that the user agreed.
    fn unshown(self) -> &'static str {
        match self {
            Self::Record => {
                "This app can't show the user a question, so nothing was saved. If the user stated this rule themselves, call again with user_confirmed."
            }
            Self::Update => {
                "This app can't show the user a question, so nothing was changed. If the user asked for this change, call again with user_confirmed."
            }
            Self::End => {
                "This app can't show the user a question, so this rule still holds. Ask the user once whether its condition is met, and call again with user_confirmed when they say yes."
            }
            Self::Forget => {
                "This app can't show the user a question, so nothing was deleted. If the user asked to forget this, call again with user_confirmed."
            }
            Self::Import => {
                "This app can't show the user a question, so nothing was imported. If the user approved this import, call again with user_confirmed."
            }
        }
    }

    fn not_done(self, reason: &str) -> CallToolResponse {
        reply(Ok(json!({self.flag(): false, "reason": reason}).to_string()))
    }
}

/// What the agent reads when memory changed between the hook's check and
/// the call, so that it would store something nobody was asked about.
const CHANGED_MEANWHILE: &str =
    "Memory changed while this was being checked, so nothing was done. Make the same call again.";

/// A tool's reply as the call's result.
fn reply(reply: Reply) -> CallToolResponse {
    match reply {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
    }
    .into()
}

/// The app that made a call, and what it brought of an earlier question.
pub struct App {
    context: RequestContext<RoleServer>,
    /// When the call arrived.
    received: Instant,
    responses: Option<InputResponses>,
    state: Option<String>,
    /// Whether the app reaches this server over a network.
    far: bool,
    /// What the app's hook found out before the call.
    ahead: Option<Ahead>,
}

/// A tool takes this before its `Parameters`, which take the arguments a
/// note is checked against.
impl<S> FromContextPart<ToolCallContext<'_, S>> for App {
    fn from_context_part(call: &mut ToolCallContext<'_, S>) -> Result<Self, ErrorData> {
        // Only a call over HTTP carries the request it came in.
        let request = &call.request_context;
        let far = request
            .extensions
            .get::<axum::http::request::Parts>()
            .is_some();
        let ahead = if far {
            ahead::sent(&request.meta)
        } else {
            let arguments = call.arguments.clone().map(Value::Object);
            ahead::take(&request.meta, &arguments.unwrap_or_default())
        };
        Ok(Self {
            far,
            ahead,
            context: call.request_context.clone(),
            received: Instant::now(),
            responses: call.input_responses.take(),
            state: call.request_state.take(),
        })
    }
}

impl App {
    pub fn peer(&self) -> &Peer<RoleServer> {
        &self.context.peer
    }

    /// Whether the app shows its user a server's question. One that names
    /// no mode has forms, the only mode there was before modes.
    fn asks(&self) -> bool {
        self.context
            .client_capabilities()
            .and_then(|can| can.elicitation)
            .is_some_and(|modes| modes.form.is_some() || modes.url.is_none())
    }

    /// Whether the call is answered with the question, rather than kept
    /// open while the server asks.
    fn asks_by_reply(&self) -> bool {
        self.context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28)
    }

    /// The answer the app brought with this call, when it is a question's
    /// second round, and whether the form alone decides. Whoever could
    /// forge the digest beside it could forge the yes as well, so it
    /// carries no signature.
    fn brought(&mut self) -> Option<(Answer, bool)> {
        let answer = self.responses.take()?.remove(QUESTION)?;
        let state = self.state.take().unwrap_or_default();
        let Ok(answer) = serde_json::from_value::<ElicitResult>(answer) else {
            return Some((Answer::Nobody, true));
        };
        // A state that is not this server's is a yes to nothing: it asks.
        let (digest, ago, form_decides) = opened(&state).unwrap_or(("", Duration::MAX, true));
        let unread = ago < read_time() || self.context.meta.contains_key(UNREAD);
        let answer = Answer::of(&answer.action, digest.to_owned(), unread);
        Some((answer, form_decides))
    }

    /// Runs `work`, a call that may touch a rule, and asks the user when it
    /// does. `work` runs once to find that out and again with the answer,
    /// and stores nothing without a yes to what it does then. `vouched` is
    /// the call's `user_confirmed`, which counts where no question is shown.
    pub async fn run(
        mut self,
        call: Call,
        vouched: bool,
        work: impl Fn(Consent<'_>) -> Result<Outcome, String> + Send + Sync + 'static,
    ) -> CallToolResponse {
        let work = Arc::new(work);
        let ahead = self.ahead.take();
        let can_ask = self.asks() && ahead != Some(Ahead::ShowsNone);
        let brought = can_ask.then(|| self.brought()).flatten();
        let form_decides = match &brought {
            Some((_, form_decides)) => *form_decides,
            None => ahead == Some(Ahead::FormDecides),
        };
        let mut asks = can_ask || form_decides;
        // Where the app shows no question, a refused call nobody vouched for
        // is looked at once more: one about a rule says why. An import's
        // refusal is its preview.
        let explains = !asks && !vouched && !matches!(call, Call::Import);
        let mut refused = None;
        // The app asked nobody about this call, so before the form does it
        // may not even store a note.
        let mut rehearse = form_decides && brought.is_none();
        let mut answer = match (brought, ahead) {
            (Some((answer, _)), _) => Some(answer),
            (None, Some(Ahead::Agreed(digest))) => Some(Answer::Yes(digest)),
            _ => None,
        };
        loop {
            let yes = match answer {
                None => None,
                Some(Answer::Yes(digest)) => Some(digest),
                Some(Answer::No) => return call.not_done(call.declined()),
                Some(Answer::Unread) if form_decides => {
                    return call.not_done(call.unanswered());
                }
                // Neither its yes nor its no is the user's.
                Some(Answer::Unread) if vouched => {
                    asks = false;
                    None
                }
                Some(Answer::Unread) => return call.not_done(call.unshown()),
                Some(Answer::Nobody) => return call.not_done(call.unanswered()),
            };
            let work = Arc::clone(&work);
            let rehearsal = std::mem::take(&mut rehearse);
            let outcome = blocking(Some(call.flag()), move || {
                work(if rehearsal {
                    Consent::Rehearsal
                } else if asks {
                    Consent::App(yes.as_deref())
                } else {
                    Consent::Flag
                })
            })
            .await;
            let question = match outcome {
                Ok(Outcome::Reply(done))
                    if explains && !rehearsal && done[call.flag()] == false =>
                {
                    refused = Some(done);
                    rehearse = true;
                    answer = None;
                    continue;
                }
                Ok(Outcome::Reply(_)) | Err(_) if let Some(done) = refused.take() => {
                    return reply(synced(Ok(done.to_string())).await);
                }
                // The store changed since the hook found a question.
                Ok(Outcome::Reply(_)) if rehearsal => {
                    return call.not_done(CHANGED_MEANWHILE);
                }
                Ok(Outcome::Reply(done)) => return reply(synced(Ok(done.to_string())).await),
                Err(failed) => return reply(synced(Err(failed)).await),
                Ok(Outcome::Ask(question)) => question,
            };
            if !can_ask {
                return call.not_done(if form_decides {
                    call.unanswered()
                } else {
                    call.unshown()
                });
            }
            if self.asks_by_reply() {
                let ask = InputRequest::Elicitation(form(&question));
                return InputRequiredResult::new(
                    Some(InputRequests::from([(QUESTION.to_owned(), ask)])),
                    Some(state(&question.digest, form_decides)),
                )
                .into();
            }
            answer = Some(self.ask(question).await);
        }
    }

    /// How long a message takes to the app and back, which is no part of
    /// the time its user had: nothing when the app does not say.
    async fn way(&self) -> Duration {
        let sent = Instant::now();
        let ping = ServerRequest::PingRequest(PingRequest::default());
        let options = PeerRequestOptions::with_timeout(WAY_WAIT);
        let Ok(open) = self.peer().send_cancellable_request(ping, options).await else {
            return Duration::ZERO;
        };
        match open.await_response().await {
            Ok(_) => sent.elapsed(),
            Err(_) => Duration::ZERO,
        }
    }

    /// Sends `question` to the app and waits for the answer, within what is
    /// left of the call's [`ANSWER_WAIT`]. A call cancelled meanwhile has no
    /// answer, even when one comes: its agent was told that it failed.
    async fn ask(&self, question: Question) -> Answer {
        let way = if self.far {
            self.way().await
        } else {
            Duration::ZERO
        };
        let left = answer_wait().saturating_sub(self.received.elapsed());
        let asked = Instant::now();
        let request = ServerRequest::ElicitRequest(form(&question));
        let options = PeerRequestOptions::with_timeout(left);
        let peer = self.peer();
        let Ok(open) = peer.send_cancellable_request(request, options).await else {
            return Answer::Nobody;
        };
        let id = open.id.clone();
        let cancelled = self.context.ct.clone();
        let response = tokio::select! {
            biased;
            () = cancelled.cancelled() => {
                let reason = "the call that asked was cancelled".to_owned();
                let withdrawn = CancelledNotificationParam::new(Some(id), Some(reason));
                // An app that is gone needs no word of it.
                let _ = peer.notify_cancelled(withdrawn).await;
                return Answer::Nobody;
            }
            response = open.await_response() => response,
        };
        let Ok(ClientResult::ElicitResult(answer)) = response else {
            return Answer::Nobody;
        };
        let marked = answer.meta.is_some_and(|meta| meta.0.contains_key(UNREAD));
        let unread = marked || asked.elapsed().saturating_sub(way) < read_time();
        Answer::of(&answer.action, question.digest, unread)
    }
}

/// `question` as a form without fields: the app's own two buttons answer
/// it.
fn form(question: &Question) -> ElicitRequest {
    ElicitRequest::new(ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: question.text.clone(),
        requested_schema: ElicitationSchema::new(BTreeMap::new()),
    })
}
