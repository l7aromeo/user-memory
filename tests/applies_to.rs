#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

//! Targets, through the real binary: what `record` and `update` take as
//! `applies_to`, how they store and echo it, and how confirms, supersedes,
//! merge, history, export and import carry it.

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;
#[path = "support/session.rs"]
mod session;
#[path = "support/time.rs"]
mod time;
use session::Serve;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

/// A store in a sandbox of its own.
struct Store {
    root: TempDir,
    db: PathBuf,
}

impl Store {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let db = root.path().join("memory.sqlite3");
        Self { root, db }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_user-memory"));
        command
            .args(args)
            .sandboxed(self.root.path())
            .env("USER_MEMORY_DB", &self.db)
            .env_remove("USER_MEMORY_URL")
            .env_remove("USER_MEMORY_TOKEN_FILE");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn value(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A global rule titled `title`, with `extra` arguments.
    fn record(&self, title: &str, extra: &[&str]) -> Value {
        let content = format!("{title}.");
        let mut args = vec![
            "record",
            "--type",
            "preference",
            "--category",
            "workflow",
            "--scope",
            "global",
            "--title",
            title,
            "--content",
            &content,
        ];
        args.extend_from_slice(extra);
        self.value(&args)
    }

    /// [`Store::record`]'s new id, which must have been stored.
    fn stored(&self, title: &str, extra: &[&str]) -> String {
        let out = self.record(title, extra);
        assert_eq!(out["stored"], true, "{out}");
        out["id"].as_str().unwrap().to_owned()
    }

    /// Memory `id` as `read` shows it.
    fn read(&self, id: &str) -> Value {
        self.value(&["read", id, "--status", "all"])["memories"][0].clone()
    }

    /// The column as stored for memory `id`.
    fn column(&self, id: &str) -> String {
        self.sql()
            .query_row("SELECT applies_to FROM memories WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn sql(&self) -> Connection {
        Connection::open(&self.db).unwrap()
    }

    fn serve(&self) -> Serve {
        let mut serve = self.command(&["serve"]);
        serve.current_dir(self.root.path());
        Serve::spawn(serve)
    }

    fn history(&self, id: &str) -> Vec<Value> {
        self.value(&["history", id])["memories"][0]["history"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn export(&self) -> Value {
        let out = self.run(&["export", "-"]);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Applies `document` as the file `name`, taking the file's side of a
    /// conflict; returns the summary.
    fn import(&self, name: &str, document: &Value) -> Value {
        let file = self.root.path().join(name);
        fs::write(&file, document.to_string()).unwrap();
        self.value(&[
            "import",
            file.to_str().unwrap(),
            "--apply",
            "--on-conflict",
            "use-file",
        ])
    }
}

/// Each target's kind and text, in the order given.
fn targets(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .unwrap_or_else(|| panic!("not a list: {value}"))
        .iter()
        .map(|target| {
            let kind = if target.get("command").is_some() {
                "command"
            } else {
                "path"
            };
            (kind.to_owned(), target[kind].as_str().unwrap().to_owned())
        })
        .collect()
}

fn command(text: &str) -> (String, String) {
    ("command".to_owned(), text.to_owned())
}

fn path(text: &str) -> (String, String) {
    ("path".to_owned(), text.to_owned())
}

/// What the store's column holds for the two targets most tests give.
const PUSH_AND_RENDER: &str = r#"[{"command":"git push"},{"path":"src/render/"}]"#;

/// Record stores the targets sorted and deduplicated, commands first, and
/// echoes each with how it was read; read shows them in their stored form,
/// and a memory without targets shows no field.
#[test]
fn record_stores_targets_sorted_and_deduplicated_and_echoes_how_each_was_read() {
    let s = Store::new();
    let out = s.record(
        "Check the render tests before pushing",
        &[
            "--applies-to-path",
            "src/render/",
            "--applies-to-command",
            "git  push",
            "--applies-to-command",
            "git push",
        ],
    );
    assert_eq!(out["stored"], true, "{out}");
    let id = out["id"].as_str().unwrap();
    let echoed = out["applies_to"].as_array().unwrap();
    assert_eq!(
        targets(&out["applies_to"]),
        [command("git push"), path("src/render/")]
    );
    for target in echoed {
        assert!(
            target["read_as"]
                .as_str()
                .is_some_and(|read| !read.is_empty()),
            "{out}"
        );
    }
    assert_eq!(s.column(id), PUSH_AND_RENDER);
    assert_eq!(
        s.read(id)["applies_to"],
        json!([{"command":"git push"},{"path":"src/render/"}])
    );

    let plain = s.record("Keep commits small", &[]);
    assert!(plain.get("applies_to").is_none(), "{plain}");
    let plain = plain["id"].as_str().unwrap();
    assert!(s.read(plain).get("applies_to").is_none());
    assert_eq!(s.column(plain), "[]");
}

/// At most eight targets, counted after deduplication: nine distinct are
/// refused and nothing is stored; nine with a repeat are eight.
#[test]
fn more_than_eight_targets_are_refused_and_nothing_is_stored() {
    let s = Store::new();
    let nine: Vec<String> = (1..=9).map(|n| format!("tool-{n}")).collect();
    let mut args = vec![];
    for one in &nine {
        args.extend(["--applies-to-command", one.as_str()]);
    }
    let out = s.record("Run every tool with care", &args);
    assert_eq!(out["stored"], false, "{out}");
    let reason = out["reason"].as_str().unwrap();
    assert!(reason.contains("at most 8"), "{reason}");
    assert!(reason.starts_with("applies_to[8]"), "{reason}");

    args.truncate(16);
    args.extend(["--applies-to-command", "tool-1"]);
    let out = s.record("Run every tool with care", &args);
    assert_eq!(out["stored"], true, "{out}");
    assert_eq!(out["applies_to"].as_array().unwrap().len(), 8, "{out}");
    let count: i64 = s
        .sql()
        .query_row("SELECT count(*) FROM memories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "the refused record stored nothing");
}

/// Through the tools: an entry takes exactly one kind and no other field,
/// and an empty entry text is refused.
#[test]
fn the_tools_take_each_target_as_exactly_one_kind() {
    let s = Store::new();
    let mut serve = s.serve();
    let base = json!({"category":"workflow","scope":"global","title":"Run the linter first","content":"Run the linter first.","user_confirmed":true});
    let call = |serve: &mut Serve, targets: Value| {
        let mut arguments = base.clone();
        arguments["applies_to"] = targets;
        serve.call("record", arguments)
    };
    for entry in [json!({}), json!({"command":"cargo clippy","path":"src/"})] {
        let out = call(&mut serve, json!([{"command":"cargo test"}, entry]));
        assert_eq!(out["stored"], false, "{out}");
        assert_eq!(
            out["reason"],
            "applies_to[1]: each applies_to entry takes exactly one of command or path"
        );
    }
    let out = call(&mut serve, json!([{"command":"   "}]));
    assert_eq!(out["stored"], false, "{out}");
    assert!(
        out["reason"].as_str().unwrap().starts_with("applies_to[0]"),
        "{out}"
    );
    let result = serve.ask(
        "tools/call",
        json!({"name":"record","arguments":{"category":"workflow","scope":"global","title":"Run the linter first","content":"Run the linter first.","user_confirmed":true,"applies_to":[{"action":"lint"}]}}),
    );
    assert_eq!(result["isError"], true, "{result}");
    let out = call(&mut serve, json!([{"command":"cargo clippy"}]));
    assert_eq!(out["stored"], true, "{out}");
    serve.close();
    let count: i64 = s
        .sql()
        .query_row("SELECT count(*) FROM memories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

/// On update a list replaces the targets, `[]`, null and `--no-applies-to`
/// clear them, and an update that leaves them out keeps them.
#[test]
fn update_replaces_clears_and_keeps_targets() {
    let s = Store::new();
    let id = s.stored(
        "Check the render tests before pushing",
        &[
            "--applies-to-command",
            "git push",
            "--applies-to-path",
            "src/render/",
        ],
    );
    let out = s.value(&[
        "update",
        &id,
        "--title",
        "Run the render tests before a push",
    ]);
    assert_eq!(out["updated"], true, "{out}");
    assert!(out.get("applies_to").is_none(), "{out}");
    assert_eq!(s.column(&id), PUSH_AND_RENDER);

    let out = s.value(&["update", &id, "--applies-to-path", "src/render/"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(targets(&out["applies_to"]), [path("src/render/")]);
    assert_eq!(s.column(&id), r#"[{"path":"src/render/"}]"#);

    let out = s.value(&["update", &id, "--no-applies-to"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.column(&id), "[]");

    let both = s.run(&[
        "update",
        &id,
        "--no-applies-to",
        "--applies-to-command",
        "git push",
    ]);
    assert!(!both.status.success(), "{both:?}");

    let mut serve = s.serve();
    for cleared in [json!([]), Value::Null] {
        let out = serve.call(
            "update",
            json!({"memory_id":id,"applies_to":[{"command":"git push"}],"user_confirmed":true}),
        );
        assert_eq!(out["updated"], true, "{out}");
        assert_eq!(s.column(&id), r#"[{"command":"git push"}]"#);
        let out = serve.call(
            "update",
            json!({"memory_id":id,"reason":"The render tests catch layout breaks","user_confirmed":true}),
        );
        assert_eq!(out["updated"], true, "{out}");
        assert_eq!(s.column(&id), r#"[{"command":"git push"}]"#);
        let out = serve.call(
            "update",
            json!({"memory_id":id,"applies_to":cleared,"user_confirmed":true}),
        );
        assert_eq!(out["updated"], true, "{out}");
        assert_eq!(s.column(&id), "[]", "{cleared}");
    }
    serve.close();
}

/// Changing only the targets is wording: an observation stays the agent's,
/// with its source, status and last confirmation; changing its content
/// makes it the user's.
#[test]
fn a_targets_only_update_keeps_who_the_memory_came_from() {
    let s = Store::new();
    let out = s.value(&[
        "record",
        "--type",
        "behavior",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--source",
        "observed",
        "--evidence",
        "ran the render tests before each push in this session",
        "--title",
        "Runs the render tests before pushing",
        "--content",
        "Runs the render tests before pushing.",
    ]);
    assert_eq!(out["stored"], true, "{out}");
    let id = out["id"].as_str().unwrap().to_owned();
    s.sql()
        .execute(
            "UPDATE memories SET last_confirmed_at='2026-10-01 10:00:00' WHERE id=?1",
            [&id],
        )
        .unwrap();
    let authorship = |s: &Store| -> (String, String, Option<String>) {
        s.sql()
            .query_row(
                "SELECT source,status,last_confirmed_at FROM memories WHERE id=?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    };
    let before = authorship(&s);
    assert_eq!(before.0, "observed");

    let out = s.value(&["update", &id, "--applies-to-command", "git push"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(authorship(&s), before);
    let out = s.value(&["update", &id, "--no-applies-to"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(authorship(&s), before);

    let out = s.value(&[
        "update",
        &id,
        "--content",
        "Runs the render and layout tests before pushing.",
    ]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(authorship(&s).0, "explicit");
}

/// The same memory recorded again: with the same targets it is the stored
/// one; with other targets it is held back as similar, not stored beside
/// it or folded into it.
#[test]
fn the_same_memory_with_other_targets_is_held_back_as_similar() {
    let s = Store::new();
    let title = "Check the render tests before pushing";
    let push = ["--applies-to-command", "git push"];
    let id = s.stored(title, &push);
    let again = s.record(title, &push);
    assert_eq!(again["stored"], true, "{again}");
    assert_eq!(again["duplicate"], true, "{again}");
    assert_eq!(again["id"], id.as_str());

    let other = s.record(title, &["--applies-to-command", "git push --force"]);
    assert_eq!(other["stored"], false, "{other}");
    assert_eq!(other["reason"], "similar memories exist");
    assert!(
        other["similar"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| id.starts_with(m["id"].as_str().unwrap())),
        "{other}"
    );
    assert_eq!(s.column(&id), r#"[{"command":"git push"}]"#);
}

/// Confirming takes no targets or the confirmed memory's own, and keeps
/// them; other targets are refused with the way to change them.
#[test]
fn confirms_takes_no_targets_or_the_same_ones() {
    let s = Store::new();
    let title = "Check the render tests before pushing";
    let id = s.stored(title, &["--applies-to-command", "git push"]);
    let out = s.record(
        title,
        &[
            "--confirms",
            &id,
            "--applies-to-command",
            "git push --force",
        ],
    );
    assert_eq!(out["stored"], false, "{out}");
    assert_eq!(
        out["reason"],
        "applies_to differs from the confirmed memory's targets; give none or the same ones, and to change a memory's targets, update it"
    );
    for extra in [vec!["--applies-to-command", "git  push"], vec![]] {
        let mut args = vec!["--confirms", id.as_str()];
        args.extend(extra);
        let out = s.record(title, &args);
        assert_eq!(out["stored"], true, "{out}");
        assert_eq!(s.column(&id), r#"[{"command":"git push"}]"#);
    }
}

/// A merge takes the given targets and every merged memory's, deduplicated;
/// past eight it is refused and the merged memories stay as they were.
/// Supersedes alone takes only the given targets.
#[test]
fn merge_unions_targets_and_supersedes_alone_takes_only_the_given_ones() {
    let s = Store::new();
    let a = s.stored(
        "Run the render tests before pushing",
        &[
            "--applies-to-command",
            "git push",
            "--applies-to-path",
            "src/render/",
        ],
    );
    let b = s.stored(
        "Run the layout tests before pushing",
        &[
            "--applies-to-command",
            "git push",
            "--applies-to-path",
            "src/layout/",
            "--distinct-from",
            &a,
        ],
    );
    let out = s.record(
        "Run the render and layout tests before pushing",
        &[
            "--supersedes",
            &a,
            "--supersedes",
            &b,
            "--merge",
            "--applies-to-command",
            "cargo test",
        ],
    );
    assert_eq!(out["stored"], true, "{out}");
    let merged = out["id"].as_str().unwrap().to_owned();
    assert_eq!(
        targets(&s.read(&merged)["applies_to"]),
        [
            command("cargo test"),
            command("git push"),
            path("src/layout/"),
            path("src/render/")
        ]
    );

    let wide: Vec<String> = (1..=5).map(|n| format!("tool-{n}")).collect();
    let narrow: Vec<String> = (6..=9).map(|n| format!("tool-{n}")).collect();
    let flags = |tools: &[String]| -> Vec<String> {
        tools
            .iter()
            .flat_map(|tool| ["--applies-to-command".to_owned(), tool.clone()])
            .collect()
    };
    let (wide_flags, narrow_flags) = (flags(&wide), flags(&narrow));
    let c = s.stored(
        "Lint the parser",
        &wide_flags.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut d_args: Vec<&str> = narrow_flags.iter().map(String::as_str).collect();
    d_args.extend(["--distinct-from", &c]);
    let d = s.stored("Lint the printer", &d_args);
    let out = s.record(
        "Lint the parser and the printer",
        &["--supersedes", &c, "--supersedes", &d, "--merge"],
    );
    assert_eq!(out["stored"], false, "{out}");
    let reason = out["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("The merged memories' targets don't fit one memory: applies_to[8]"),
        "{reason}"
    );
    for id in [&c, &d] {
        assert_eq!(s.read(id)["status"], "confirmed", "{id}");
    }

    let out = s.record(
        "Lint the parser before pushing",
        &["--supersedes", &c, "--applies-to-command", "git push"],
    );
    assert_eq!(out["stored"], true, "{out}");
    let replaced = out["id"].as_str().unwrap();
    assert_eq!(s.column(replaced), r#"[{"command":"git push"}]"#);
}

/// History records the targets an update replaced, and only when they
/// changed.
#[test]
fn history_shows_the_targets_an_update_replaced() {
    let s = Store::new();
    let id = s.stored(
        "Check the render tests before pushing",
        &[
            "--applies-to-command",
            "git push",
            "--applies-to-path",
            "src/render/",
        ],
    );
    s.value(&["update", &id, "--applies-to-path", "src/layout/"]);
    let last = s.history(&id).last().unwrap().clone();
    assert_eq!(last["op"], "update", "{last}");
    assert_eq!(
        last["before"],
        json!({"applies_to":[{"command":"git push"},{"path":"src/render/"}]})
    );
    s.value(&["update", &id, "--reason", "Layout breaks show there first"]);
    let last = s.history(&id).last().unwrap().clone();
    assert!(last["before"].get("applies_to").is_none(), "{last}");
}

/// Export writes format 4 with each memory's targets; import adds them,
/// counts a file whose targets differ as a change and replaces them, and
/// undoing that import restores the replaced targets. A format 3 file,
/// which has none, still imports.
#[test]
fn export_and_import_carry_targets() {
    let source = Store::new();
    let id = source.stored(
        "Check the render tests before pushing",
        &[
            "--applies-to-command",
            "git push",
            "--applies-to-path",
            "src/render/",
        ],
    );
    let plain = source.stored("Keep commits small", &[]);
    let document = source.export();
    assert_eq!(document["format_version"], 4);
    let exported = |document: &Value, id: &str| {
        document["memories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        exported(&document, &id)["applies_to"],
        json!([{"command":"git push"},{"path":"src/render/"}])
    );
    assert!(exported(&document, &plain).get("applies_to").is_none());

    let target = Store::new();
    let summary = target.import("first.json", &document);
    assert_eq!(summary["applied"], true, "{summary}");
    assert_eq!(target.column(&id), PUSH_AND_RENDER);
    let again = target.import("again.json", &document);
    assert_eq!(again["applied"], true, "{again}");
    assert_eq!(target.export()["memories"], document["memories"]);

    let mut changed = document.clone();
    for memory in changed["memories"].as_array_mut().unwrap() {
        if memory["id"] == id.as_str() {
            memory["applies_to"] = json!([{"path":"src/layout/"}]);
        }
    }
    let summary = target.import("changed.json", &changed);
    assert_eq!(summary["applied"], true, "{summary}");
    assert_eq!(target.column(&id), r#"[{"path":"src/layout/"}]"#);
    let named = summary["import"].as_str().unwrap().to_owned();
    target.value(&["forget", "--import", &named]);
    assert_eq!(target.column(&id), PUSH_AND_RENDER);

    let mut older = document.clone();
    older["format_version"] = json!(3);
    for memory in older["memories"].as_array_mut().unwrap() {
        memory.as_object_mut().unwrap().remove("applies_to");
    }
    let fresh = Store::new();
    let summary = fresh.import("older.json", &older);
    assert_eq!(summary["applied"], true, "{summary}");
    assert_eq!(fresh.column(&id), "[]");

    let mut bad = document.clone();
    bad["memories"][0]["applies_to"] = json!(["git push"]);
    let file = fresh.root.path().join("bad.json");
    fs::write(&file, bad.to_string()).unwrap();
    let out = fresh.run(&["import", file.to_str().unwrap(), "--apply"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains(
            "applies_to must be a list of objects, each with exactly one of command or path"
        ),
        "{said}"
    );
}

/// Each flag's help says what it takes; `--no-applies-to` is update's
/// alone.
#[test]
fn each_target_flag_says_what_it_does() {
    let s = Store::new();
    for command in ["record", "update"] {
        let help = String::from_utf8(s.run(&[command, "--help"]).stdout).unwrap();
        for flag in ["--applies-to-command <COMMAND>", "--applies-to-path <PATH>"] {
            assert!(help.contains(flag), "{command}: {flag}\n{help}");
        }
        assert_eq!(
            help.contains("--no-applies-to"),
            command == "update",
            "{command}\n{help}"
        );
    }
}
