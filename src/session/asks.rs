//! The question about a rule in Claude Code's own permission prompt. The
//! pre-tool hook finds the question the call would ask and answers "ask"
//! with it, so the user is asked once, where they answer everything else.
//!
//! A permission prompt waits until someone answers, so the hook asks only in
//! a turn a person wrote in. In any other the call goes on and the server
//! shows its form, which the app closes at once when nobody is there. So
//! does every failure here: without a word from this hook, the call asks
//! for itself.

use super::{
    HookClient, hook_time,
    recall::{self, State},
};
use crate::{
    asking::ahead::{self, Ahead},
    memory::{ASKING_TOOLS, Question, Write, budget, until::Zone},
    setup,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// The most the hook spends finding the question. It runs the whole write,
/// which embeds the memory first and waits up to 6 s for a cold model
/// (`RECORD_EMBED_TIMEOUT`); the rest is for the store's write lock and the
/// way to a memory server. Setup gives the hook a little more.
pub(crate) const ASK_LIMIT: Duration = Duration::from_secs(15);

/// What opens a prompt that Claude Code or its app wrote, not a person:
/// another session's message (one that arrives during a turn reads "...sent
/// a message while you were working:"), a finished background task, and the
/// app's own events.
const NOT_TYPED: [&str; 5] = [
    super::TASK_NOTIFICATION,
    "<cross-session-message",
    "Another Claude session sent a message",
    "<ci-monitor-event>",
    "<side-sessions-event>",
];

/// Whether a person wrote `prompt`. One in a form this list does not know
/// counts as theirs: a question too many is better than one not shown.
pub(super) fn typed(prompt: &str) -> bool {
    let prompt = prompt.trim_start();
    !NOT_TYPED.iter().any(|opening| prompt.starts_with(opening))
}

/// Notes for the session in `payload`, a prompt's, whether a person wrote
/// in this turn. A message that arrives while the agent works belongs to
/// the turn under way and carries its `prompt_id` (seen with 2.1.358).
pub(super) fn note_turn(client: HookClient, payload: &[u8], deadline: Instant) -> Option<()> {
    if client != HookClient::Claude {
        return None;
    }
    let prompt: Value = serde_json::from_slice(payload).ok()?;
    let snapshot = super::session_file(client, payload)?;
    State::open(&recall::path(&snapshot), deadline)
        .and_then(|mut state| {
            state.turn(
                prompt["prompt_id"].as_str().unwrap_or_default(),
                typed(prompt["prompt"].as_str().unwrap_or_default()),
            )
        })
        .ok()
}

/// Whether a person wrote in the turn the call in `bytes` belongs to; one
/// nothing is known of counts as theirs.
fn person_there(client: HookClient, bytes: &[u8], payload: &Value, deadline: Instant) -> bool {
    let known = || {
        let snapshot = super::session_file(client, bytes)?;
        let state = State::open(&recall::path(&snapshot), deadline).ok()?;
        state.typed_in(payload["prompt_id"].as_str()?).ok()?
    };
    known().unwrap_or(true)
}

/// The line below the question. The user reads it in the prompt, and with
/// nobody there to see one (`claude -p`) the agent gets it as the reason
/// its call did not run.
fn without_a_yes(tool: &str) -> &'static str {
    match tool {
        "record" => "Without a yes, nothing is saved.",
        "forget" => "Without a yes, nothing is deleted.",
        "import" => "Without a yes, nothing is imported.",
        _ => "Without a yes, nothing is changed.",
    }
}

/// The tool of this program that `payload` calls and that may touch a rule,
/// whatever name its server has in the app.
pub(super) fn asking_tool(name: &str) -> Option<&str> {
    let (_, tool) = name.strip_prefix("mcp__")?.rsplit_once("__")?;
    ASKING_TOOLS.contains(&tool).then_some(tool)
}

/// What the pre-tool hook prints for the call of `tool` in `bytes`: the
/// question about a rule for the app's own prompt, or nothing.
pub(super) async fn ask(client: HookClient, tool: &str, bytes: &[u8]) -> Option<String> {
    let deadline = Instant::now() + hook_time(ASK_LIMIT);
    let payload: Value = serde_json::from_slice(bytes).ok()?;
    let id = payload["tool_use_id"].as_str()?;
    let arguments = &payload["tool_input"];
    let write = Write::of(tool, arguments)?;
    if client == HookClient::Codex {
        // Its approval policy `never`: it would answer the form itself.
        if payload["permission_mode"] == "bypassPermissions" {
            ahead::note(id, arguments, Ahead::ShowsNone).ok()?;
        }
        return None;
    }
    if !person_there(client, bytes, &payload, deadline) {
        return None;
    }
    let question = tokio::time::timeout_at(deadline.into(), find(tool, arguments, write, deadline))
        .await
        .ok()??;
    ahead::note(id, arguments, Ahead::Agreed(question.digest)).ok()?;
    let words = format!("{}\n{}", question.brief, without_a_yes(tool));
    let event = payload["hook_event_name"].as_str().unwrap_or("PreToolUse");
    Some(
        json!({"hookSpecificOutput": {"hookEventName": event, "permissionDecision": "ask",
                                      "permissionDecisionReason": words}})
        .to_string(),
    )
}

/// The question `write`, the call of `tool` with `arguments`, would ask on
/// the store setup names.
async fn find(tool: &str, arguments: &Value, write: Write, deadline: Instant) -> Option<Question> {
    if let Some(server) = setup::configured_remote().ok()? {
        return server.question(tool, arguments).await.ok()?;
    }
    let db = super::db_path();
    // A store the hook would only create is not the one the call uses.
    if !db.exists() {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        budget::until(Some(deadline), || write.question(&db, Zone::Local))
    })
    .await
    .ok()?
    .ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_messages_no_person_wrote_leave_the_question_to_the_form() {
        for prompt in [
            "<cross-session-message from=\"uds:/tmp/a.sock\">\ngo on\n</cross-session-message>",
            "Another Claude session sent a message:\n<cross-session-message from=\"a\">",
            "Another Claude session sent a message while you were working:\n<cross-session-message from=\"a\">",
            "\n<task-notification>\n<task-id>b1</task-id>",
            "<ci-monitor-event>A check failed</ci-monitor-event>",
            "<side-sessions-event>",
        ] {
            assert!(!typed(prompt), "{prompt}");
        }
        for prompt in ["go on", "", "What is <task-notification>?", "<b>yes</b>"] {
            assert!(typed(prompt), "{prompt}");
        }
    }

    #[test]
    fn the_programs_tools_are_known_under_any_server_name() {
        for (name, tool) in [
            ("mcp__user-memory__record", Some("record")),
            ("mcp__my__memory__forget", Some("forget")),
            ("mcp__plugin_um_user-memory__import", Some("import")),
            ("mcp__user-memory__search", None),
            ("record", None),
            ("Bash", None),
        ] {
            assert_eq!(asking_tool(name), tool, "{name}");
        }
    }
}
