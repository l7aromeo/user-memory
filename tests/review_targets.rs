#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

//! Review's targets kinds (#326), through the real binary: memories with
//! no targets proposed for targets, the user's choice that one needs none,
//! and targets too narrow or too broad by what sessions did, from use
//! written through `POST /use`.

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;
#[path = "support/session.rs"]
mod session;
#[path = "support/time.rs"]
mod time;
use session::Serve;
use time::STUCK;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
};
use tempfile::{TempDir, tempdir};

/// The shared token file's token, which may write.
const SHARED: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
/// The project the tests' sessions work in.
const PROJECT: &str = "github.com/example/app";
/// Read sessions that make targets too narrow (`NARROW_READS`).
const NARROW_READS: usize = 3;
/// Shown sessions that make targets too broad (`BROAD_SHOWN`).
const BROAD_SHOWN: usize = 10;

/// A memory server on its own store, whose use the tests write.
struct Host {
    root: TempDir,
    child: Child,
    address: String,
    sessions: usize,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Host {
    fn start() -> Self {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("data")).unwrap();
        fs::write(root.path().join("access-token"), SHARED).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_user-memory"))
            .args(["host", "--listen", "127.0.0.1:0", "--db"])
            .arg(root.path().join("data").join("memories.sqlite3"))
            .arg("--token-file")
            .arg(root.path().join("access-token"))
            .sandboxed(root.path())
            .env_remove("USER_MEMORY_DB")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line
            .trim()
            .strip_prefix("Listening: http://")
            .and_then(|rest| rest.strip_suffix("/mcp"))
            .unwrap_or_else(|| panic!("{line}"))
            .to_owned();
        Self {
            root,
            child,
            address,
            sessions: 0,
        }
    }

    fn db(&self) -> PathBuf {
        self.root.path().join("data").join("memories.sqlite3")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_user-memory"))
            .args(args)
            .sandboxed(self.root.path())
            .env("USER_MEMORY_DB", self.db())
            .env_remove("USER_MEMORY_URL")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// `user-memory ARGS` on the server's store, as its operator would.
    fn cli(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A global memory of `memory_type` titled `title`, with `extra`
    /// arguments: its id.
    fn record(&self, memory_type: &str, title: &str, content: &str, extra: &[&str]) -> String {
        let mut args = vec![
            "record",
            "--type",
            memory_type,
            "--category",
            "workflow",
            "--scope",
            "global",
            "--title",
            title,
            "--content",
            content,
        ];
        args.extend_from_slice(extra);
        let out = self.cli(&args);
        assert_eq!(out["stored"], true, "{out}");
        out["id"].as_str().unwrap().to_owned()
    }

    /// An agent's note of what the user did: its id.
    fn note(&self, title: &str, content: &str) -> String {
        self.record(
            "behavior",
            title,
            content,
            &[
                "--source",
                "observed",
                "--evidence",
                "seen in a synthetic session",
            ],
        )
    }

    /// One new session's use of `memory`: read, shown and held as given,
    /// and whether it ran past the hold.
    fn session(
        &mut self,
        memory: &str,
        read: bool,
        shown: bool,
        held: Option<bool>,
        overridden: Option<bool>,
    ) {
        self.sessions += 1;
        let mut used = json!({"memory": memory, "project": PROJECT, "read": read, "recorded": false, "shown": shown});
        if let Some(held) = held {
            used["held"] = json!(held);
        }
        if let Some(overridden) = overridden {
            used["overridden"] = json!(overridden);
        }
        let body = json!({"origin": format!("claude:session/s{}", self.sessions), "uses": [used]});
        let (status, reply) = self.post(&body.to_string());
        assert_eq!(status, 200, "{reply}");
    }

    fn post(&self, body: &str) -> (u16, String) {
        let mut socket = TcpStream::connect(&self.address).unwrap();
        socket.set_read_timeout(Some(STUCK)).unwrap();
        write!(
            socket,
            "POST /use HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAuthorization: Bearer {SHARED}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            self.address,
            body.len(),
        )
        .unwrap();
        let mut response = Vec::new();
        socket.read_to_end(&mut response).unwrap();
        let text = String::from_utf8_lossy(&response).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }

    /// Every group of a review with the most groups.
    fn review(&self, extra: &[&str]) -> Value {
        let mut args = vec!["review", "--max-groups", "20"];
        args.extend_from_slice(extra);
        self.cli(&args)
    }

    fn sql(&self) -> Connection {
        Connection::open(self.db()).unwrap()
    }

    fn declined(&self, id: &str) -> bool {
        self.sql()
            .query_row(
                "SELECT count(*) FROM memory_no_targets WHERE memory=?1",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            == 1
    }
}

/// The group of `kind` in `review`, if listed.
fn group<'a>(review: &'a Value, kind: &str) -> Option<&'a Value> {
    review["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["kind"] == kind)
}

/// The member ids of the group of `kind`, empty when it isn't listed.
fn members(review: &Value, kind: &str) -> Vec<String> {
    group(review, kind).map_or_else(Vec::new, |g| {
        g["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    })
}

/// The member `id` of the group of `kind`.
fn member<'a>(review: &'a Value, kind: &str, id: &str) -> &'a Value {
    group(review, kind)
        .and_then(|g| {
            g["members"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == id)
        })
        .unwrap_or_else(|| panic!("{kind} lists no {id}: {review}"))
}

/// The untargeted group lists rules before agents' notes, each kind by the
/// sessions that read it without a hook showing it, then by reads; a
/// memory with targets isn't listed. Each member says how it was used and
/// which of its code spans read as targets.
#[test]
fn untargeted_lists_rules_first_by_the_reads_no_hook_showed() {
    let mut s = Host::start();
    let shown_rule = s.record(
        "preference",
        "Check the render tests before pushing",
        "Run `cargo test -p render` before `git push`, and look at `src/render/` first; never `echo hi | grep h` there.",
        &[],
    );
    let missed_rule = s.record(
        "constraint",
        "Ask before deleting a branch",
        "Ask before deleting a branch.",
        &[],
    );
    let note = s.note(
        "Reviews diffs before committing",
        "Reviews diffs before committing.",
    );
    let targeted = s.record(
        "preference",
        "Sign every tag",
        "Sign every tag.",
        &["--applies-to-command", "git tag"],
    );
    s.session(&shown_rule, true, true, None, None);
    for _ in 0..2 {
        s.session(&missed_rule, true, false, None, None);
    }
    s.session(&note, true, false, None, None);
    let review = s.review(&[]);
    assert_eq!(
        members(&review, "untargeted"),
        [missed_rule.clone(), shown_rule.clone(), note.clone()]
    );
    assert!(!members(&review, "untargeted").contains(&targeted));
    let missed = member(&review, "untargeted", &missed_rule);
    assert_eq!(missed["use"], json!({"read": 2, "shown": 0}));
    assert_eq!(missed["spans"], json!([]));
    let shown = member(&review, "untargeted", &shown_rule);
    assert_eq!(shown["use"], json!({"read": 1, "shown": 1}));
    assert_eq!(
        shown["spans"],
        json!([{"command": "cargo test -p render"}, {"command": "git push"}, {"path": "src/render/"}])
    );
    let reason = group(&review, "untargeted").unwrap()["reason"]
        .as_str()
        .unwrap();
    assert!(
        reason.contains("update each with applies_to alone"),
        "{reason}"
    );
}

/// A decline keeps a memory out of the untargeted group, is an event in its
/// history, goes when targets are set, and is refused for a memory that
/// has them.
#[test]
fn a_decline_holds_until_the_memory_gets_targets() {
    let s = Host::start();
    let rule = s.record("preference", "Write concisely", "Write concisely.", &[]);
    let out = s.review(&["--no-targets", &rule[..8]]);
    assert_eq!(out["no_targets"], 1, "{out}");
    assert!(s.declined(&rule));
    assert!(!members(&out, "untargeted").contains(&rule));
    let again = s.review(&["--no-targets", &rule]);
    assert_eq!(again["no_targets"], 0, "{again}");
    let history = s.cli(&["history", &rule]);
    let ops: Vec<&str> = history["memories"][0]["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["record", "no_targets"]);

    s.cli(&["update", &rule, "--applies-to-command", "git commit"]);
    assert!(!s.declined(&rule));
    let refused = s.review(&["--no-targets", &rule]);
    assert_eq!(refused["no_targets"], false, "{refused}");
    assert_eq!(
        refused["reason"],
        format!(
            "{rule} has targets; no_targets is for a memory with none. To drop its targets, update it with applies_to: []"
        )
    );
    s.cli(&["update", &rule, "--no-applies-to"]);
    assert!(members(&s.review(&[]), "untargeted").contains(&rule));

    s.review(&["--no-targets", &rule]);
    s.cli(&["forget", &rule]);
    let left: i64 = s
        .sql()
        .query_row("SELECT count(*) FROM memory_no_targets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

/// Through the tools a decline needs the user's choice, and the refusal
/// says how to give it; nothing is recorded.
#[test]
fn a_decline_through_the_tools_needs_the_users_choice() {
    let s = Host::start();
    let rule = s.record("preference", "Write concisely", "Write concisely.", &[]);
    let mut serve = Command::new(env!("CARGO_BIN_EXE_user-memory"));
    serve
        .arg("serve")
        .sandboxed(s.root.path())
        .env("USER_MEMORY_DB", s.db())
        .env_remove("USER_MEMORY_URL")
        .current_dir(s.root.path());
    let mut serve = Serve::spawn(serve);
    let out = serve.call("review", json!({"no_targets": [rule]}));
    assert_eq!(
        out,
        json!({"no_targets": false, "reason": "Recording that memories need no targets needs the user's choice: pass user_confirmed when the user said they need none."})
    );
    assert!(!s.declined(&rule));
    let out = serve.call(
        "review",
        json!({"no_targets": [rule], "user_confirmed": true}),
    );
    assert_eq!(out["no_targets"], 1, "{out}");
    serve.close();
}

/// Targets read in three sessions since they were set and never shown are
/// too narrow; two, or one shown session, aren't; setting the targets
/// again starts the count again.
#[test]
fn narrow_targets_are_read_in_three_sessions_and_never_shown() {
    let mut s = Host::start();
    let rule = s.record(
        "preference",
        "Run the render tests before pushing",
        "Run the render tests before pushing.",
        &["--applies-to-command", "git push --force"],
    );
    for _ in 0..NARROW_READS - 1 {
        s.session(&rule, true, false, None, None);
    }
    assert!(members(&s.review(&[]), "narrow_targets").is_empty());
    s.session(&rule, true, false, None, None);
    let review = s.review(&[]);
    assert_eq!(
        members(&review, "narrow_targets"),
        std::slice::from_ref(&rule)
    );
    let listed = member(&review, "narrow_targets", &rule);
    assert_eq!(
        listed["applies_to"],
        json!([{"command": "git push --force"}])
    );
    assert_eq!(listed["use"], json!({"read": NARROW_READS}));
    let reason = group(&review, "narrow_targets").unwrap()["reason"]
        .as_str()
        .unwrap();
    assert!(
        reason.starts_with(&format!("Read in {NARROW_READS} or more sessions")),
        "{reason}"
    );

    s.cli(&["update", &rule, "--applies-to-command", "git push"]);
    assert!(members(&s.review(&[]), "narrow_targets").is_empty());
    for _ in 0..NARROW_READS {
        s.session(&rule, true, false, None, None);
    }
    assert_eq!(
        members(&s.review(&[]), "narrow_targets"),
        std::slice::from_ref(&rule)
    );
    s.session(&rule, false, true, None, None);
    assert!(members(&s.review(&[]), "narrow_targets").is_empty());
}

/// Targets shown or held in ten sessions since they were set and never
/// read are too broad, with the holds and overrides counted; nine, or one
/// read, aren't.
#[test]
fn broad_targets_are_shown_in_ten_sessions_and_never_read() {
    let mut s = Host::start();
    let rule = s.record(
        "preference",
        "Ask before pushing",
        "Ask before pushing.",
        &["--applies-to-command", "git"],
    );
    for n in 0..BROAD_SHOWN - 1 {
        let held = n % 3 == 0;
        s.session(
            &rule,
            false,
            !held,
            held.then_some(true),
            held.then_some(true),
        );
    }
    assert!(members(&s.review(&[]), "broad_targets").is_empty());
    s.session(&rule, false, true, None, None);
    let review = s.review(&[]);
    assert_eq!(
        members(&review, "broad_targets"),
        std::slice::from_ref(&rule)
    );
    let listed = member(&review, "broad_targets", &rule);
    assert_eq!(listed["applies_to"], json!([{"command": "git"}]));
    assert_eq!(
        listed["use"],
        json!({"shown": BROAD_SHOWN, "held": 3, "overridden": 3})
    );
    s.session(&rule, true, true, None, None);
    assert!(members(&s.review(&[]), "broad_targets").is_empty());
}

/// An export carries the exported memories' declines; an import adds them
/// with the memories it adds, keeps the store's choice for those it holds,
/// and drops one that names no memory of the file, or one with targets.
#[test]
fn declines_travel_with_the_memories_an_import_adds() {
    let source = Host::start();
    let rule = source.record("preference", "Write concisely", "Write concisely.", &[]);
    let kept = source.record(
        "preference",
        "Prefer short commits",
        "Prefer short commits.",
        &[],
    );
    source.review(&["--no-targets", &rule]);
    let file = source.root.path().join("export.json");
    let summary = source.cli(&["export", file.to_str().unwrap()]);
    assert_eq!(summary["no_targets"], 1, "{summary}");
    let mut document: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(document["no_targets"], json!([rule]));

    let fresh = Host::start();
    let out = fresh.cli(&["import", file.to_str().unwrap(), "--apply"]);
    assert_eq!(out["dropped_no_targets"], 0, "{out}");
    assert!(fresh.declined(&rule));
    assert!(!fresh.declined(&kept));

    // A store that already holds the memory keeps its own choice.
    let holding = Host::start();
    holding.cli(&["import", file.to_str().unwrap(), "--apply"]);
    holding.cli(&["update", &rule, "--applies-to-command", "git commit"]);
    holding.cli(&["update", &rule, "--no-applies-to"]);
    assert!(!holding.declined(&rule));
    let out = holding.cli(&[
        "import",
        file.to_str().unwrap(),
        "--apply",
        "--on-conflict",
        "keep-store",
    ]);
    assert_eq!(out["applied"], true, "{out}");
    assert!(!holding.declined(&rule));

    document["no_targets"] = json!([rule, "00000000-0000-4000-8000-000000000000", "not an id"]);
    fs::write(&file, document.to_string()).unwrap();
    let other = Host::start();
    let out = other.cli(&["import", file.to_str().unwrap(), "--apply"]);
    assert_eq!(out["dropped_no_targets"], 2, "{out}");
    assert!(other.declined(&rule));
}
