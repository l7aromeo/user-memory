//! What the pre-tool hook found out about a call before the app ran it, for
//! the `serve` that gets the call.
//!
//! Where the app asks its user for permission before a tool call, the hook
//! puts the question there. The app then runs the call only after a yes, so
//! `serve` must not ask again. The hook leaves a note under the call's id,
//! which both see, and `serve` takes it: a note counts once, and only for
//! the arguments it was written for. After a no there is no call, and the
//! note is swept later. Where nobody may be there to answer that prompt,
//! the hook skips it, and its note says that the form must ask.
//!
//! For a memory server the bridge takes the note and sends it along in the
//! call's `_meta`, from which it removes anything the app put there.

use crate::{memory::ASKING_TOOLS, private};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// The `_meta` key a bridge sends a note under.
const NOTED: &str = "user-memory/ahead";

/// The `_meta` keys that hold a tool call's id as the app's hooks see it:
/// Claude Code's (seen with 2.1.358) and Codex's (0.172.0 and 0.180.0).
const CALL_IDS: [&str; 2] = ["claudecode/toolUseId", "callId"];

/// How long a note is kept that no call came for. A permission prompt can
/// stay open overnight; past this the call asks again.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// What is known of a call before it runs.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Ahead {
    /// The app ran it after a yes to the question with this digest.
    Agreed(String),
    /// The app shows its user no question and answers for them.
    ShowsNone,
    /// The hook let the call past the app's permission prompt, for the form
    /// to be the one question: nothing but a yes there stores anything.
    FormDecides,
}

#[derive(Deserialize, Serialize)]
struct Note {
    /// The SHA-256 of the call's arguments.
    arguments: String,
    ahead: Ahead,
}

fn folder() -> Option<PathBuf> {
    Some(crate::paths::state_dir()?.join("asked"))
}

/// The note of call `id`, named by its hash: an app chooses its ids.
fn file(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{}.json", crate::setup::sha256(id.as_bytes())))
}

/// The hash of `arguments`, whatever order their fields come in.
fn hash(arguments: &Value) -> String {
    let mut arguments = arguments.clone();
    arguments.sort_all_objects();
    crate::setup::sha256(arguments.to_string().as_bytes())
}

/// Leaves `ahead` for the call `id` with `arguments`.
pub fn note(id: &str, arguments: &Value, ahead: Ahead) -> io::Result<()> {
    let folder = folder().ok_or(io::ErrorKind::NotFound)?;
    private::create_dir(&folder)?;
    sweep(&folder);
    let note = Note {
        arguments: hash(arguments),
        ahead,
    };
    let file = private::create_file(
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true),
        &file(&folder, id),
    )?;
    Ok(serde_json::to_writer(file, &note)?)
}

/// Takes the note for the call with `meta` and `arguments`, if there is one.
pub fn take(meta: &Map<String, Value>, arguments: &Value) -> Option<Ahead> {
    let id = CALL_IDS.iter().find_map(|key| meta.get(*key)?.as_str())?;
    let file = file(&folder()?, id);
    let text = fs::read(&file).ok()?;
    // One that can't be removed could count twice.
    fs::remove_file(&file).ok()?;
    let note: Note = serde_json::from_slice(&text).ok()?;
    (note.arguments == hash(arguments)).then_some(note.ahead)
}

/// Removes the notes no call came for.
fn sweep(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let written = entry.metadata().and_then(|file| file.modified());
        if written.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > KEPT)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `message`, a call on its way to a memory server, with the note for it;
/// `None` when it goes on as it came. What the app itself put there is
/// removed.
pub fn carried(message: &Value) -> Option<Value> {
    let params = message.get("params")?;
    let asks = message["method"] == "tools/call"
        && params["name"]
            .as_str()
            .is_some_and(|tool| ASKING_TOOLS.contains(&tool));
    let meta = params.get("_meta")?.as_object()?;
    let ahead = if asks {
        take(meta, params.get("arguments")?)
    } else {
        None
    };
    if ahead.is_none() && !meta.contains_key(NOTED) {
        return None;
    }
    let mut message = message.clone();
    let meta = message["params"]["_meta"].as_object_mut()?;
    meta.shift_remove(NOTED);
    if let Some(ahead) = ahead {
        meta.insert(NOTED.to_owned(), json!(ahead));
    }
    Some(message)
}

/// The note a bridge sent along in `meta`.
pub fn sent(meta: &Map<String, Value>) -> Option<Ahead> {
    Ahead::deserialize(meta.get(NOTED)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_no_call_came_for_is_swept_after_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, age: Duration| {
            let path = dir.path().join(name);
            let file = fs::File::create(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let old = write("old.json", KEPT + Duration::from_secs(60));
        let new = write("new.json", KEPT - Duration::from_secs(60));
        sweep(dir.path());
        assert!(!old.exists());
        assert!(new.exists());
    }

    #[test]
    fn the_order_of_a_calls_fields_makes_no_other_call() {
        let one = json!({"title":"a","until":{"text":"b","tag":"c"}});
        let other = json!({"until":{"tag":"c","text":"b"},"title":"a"});
        assert_eq!(hash(&one), hash(&other));
        assert_ne!(hash(&one), hash(&json!({"title":"a"})));
    }
}
