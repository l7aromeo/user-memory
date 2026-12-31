#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

//! A memory's guard (#371), through the real binary: how the store,
//! history, export and import carry it.

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;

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

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_user-memory"))
            .args(args)
            .sandboxed(self.root.path())
            .env("USER_MEMORY_DB", &self.db)
            .env_remove("USER_MEMORY_URL")
            .env_remove("USER_MEMORY_TOKEN_FILE")
            .output()
            .unwrap()
    }

    fn value(&self, args: &[&str]) -> Value {
        let out = self.run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A new global rule's id.
    fn stored(&self, title: &str) -> String {
        let out = self.value(&[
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
            &format!("{title}."),
        ]);
        assert_eq!(out["stored"], true, "{out}");
        out["id"].as_str().unwrap().to_owned()
    }

    /// The guard `read` shows of memory `id`; `None` where it shows none.
    fn guard(&self, id: &str) -> Option<Value> {
        let read = self.value(&["read", id]);
        read["memories"][0].get("guard").cloned()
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
    /// conflict.
    fn apply(&self, name: &str, document: &Value) -> Output {
        let file = self.root.path().join(name);
        fs::write(&file, document.to_string()).unwrap();
        self.run(&[
            "import",
            file.to_str().unwrap(),
            "--apply",
            "--on-conflict",
            "use-file",
        ])
    }

    /// [`Store::apply`]'s summary, which must say it was applied.
    fn import(&self, name: &str, document: &Value) -> Value {
        let out = self.apply(name, document);
        assert!(out.status.success(), "{out:?}");
        let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(summary["applied"], true, "{summary}");
        summary
    }
}

/// A guard whose examples settle it.
fn crm() -> Value {
    json!([{
        "step": "crm update_customer <id>",
        "after": ["crm get_customer <id>"],
        "holds": ["crm update_customer 41"],
        "passes": [
            "crm get_customer 41; crm update_customer 41",
            "crm get_customer 41",
            "crm list_customers"
        ]
    }])
}

/// `document` with memory `id`'s guard set to `guard`, or left out.
fn with_guard(document: &Value, id: &str, guard: Option<&Value>) -> Value {
    let mut document = document.clone();
    let memories = document["memories"].as_array_mut().unwrap();
    let memory = memories.iter_mut().find(|m| m["id"] == id).unwrap();
    let memory = memory.as_object_mut().unwrap();
    memory.remove("guard");
    if let Some(guard) = guard {
        memory.insert("guard".to_owned(), guard.clone());
    }
    document
}

/// A memory nobody wrote a guard for, one no step can show broken and one
/// with entries stay three things through read, export and import, and the
/// words come back as they were written.
#[test]
fn export_and_import_carry_every_kind_of_guard() {
    let source = Store::new();
    let unasked = source.stored("Keep commits small");
    let unseen = source.stored("Say when something did not work");
    let guarded = source.stored("Look a customer up before changing their record");
    assert_eq!(source.guard(&guarded), None);

    let document = source.export();
    assert_eq!(document["format_version"], 5);
    let document = with_guard(&document, &unseen, Some(&json!([])));
    let document = with_guard(&document, &guarded, Some(&crm()));

    let target = Store::new();
    target.import("first.json", &document);
    assert_eq!(target.guard(&unasked), None);
    assert_eq!(target.guard(&unseen), Some(json!([])));
    assert_eq!(target.guard(&guarded), Some(crm()));
    // A search names the memory without its guard, which `read` gives.
    let found = target.value(&["search", "customer"]);
    assert_eq!(found["memories"][0]["id"], guarded, "{found}");
    assert_eq!(found["memories"][0].get("guard"), None, "{found}");
    assert_eq!(target.export()["memories"], document["memories"]);
    let again = target.import("again.json", &document);
    assert_eq!(again["unchanged"], 3, "{again}");
}

/// A file whose guard differs changes the memory; the history keeps what
/// it replaced, and undoing the import gives it back, also where nobody
/// had written one.
#[test]
fn a_replaced_guard_is_in_the_history_and_comes_back_with_an_undo() {
    let s = Store::new();
    let id = s.stored("Look a customer up before changing their record");
    let plain = s.export();
    for (before, now) in [
        (None, Some(crm())),
        (Some(crm()), Some(json!([]))),
        (Some(json!([])), None),
    ] {
        s.import("before.json", &with_guard(&plain, &id, before.as_ref()));
        assert_eq!(s.guard(&id), before);
        let summary = s.import("now.json", &with_guard(&plain, &id, now.as_ref()));
        assert_eq!(s.guard(&id), now);
        let events = s.history(&id);
        let kept = &events.last().unwrap()["before"];
        assert_eq!(
            kept.get("guard"),
            Some(&before.clone().unwrap_or(Value::Null)),
            "{kept}"
        );
        assert_eq!(kept.get("content"), None, "only what changed: {kept}");

        s.value(&["forget", "--import", summary["import"].as_str().unwrap()]);
        assert_eq!(s.guard(&id), before, "undone");
        let column: Option<String> = Connection::open(&s.db)
            .unwrap()
            .query_row("SELECT guard FROM memories WHERE id=?1", [&id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(column.is_none(), before.is_none(), "{column:?}");
    }
}

/// A backup written before guards restores, with nobody asked yet.
#[test]
fn an_export_from_before_guards_still_imports() {
    let source = Store::new();
    let id = source.stored("Keep commits small");
    let mut older = source.export();
    older["format_version"] = json!(4);
    let fresh = Store::new();
    fresh.import("older.json", &older);
    assert_eq!(fresh.guard(&id), None);
}

/// A guard of another shape or size is refused, naming what it takes, and
/// nothing of the file is stored. One whose examples settle no reading is
/// kept, since the memory it belongs to matters more.
#[test]
fn an_imported_guard_is_checked_for_its_shape_alone() {
    let source = Store::new();
    let id = source.stored("Keep commits small");
    let document = source.export();
    let shape = "guard must be a list of entries, each with step and";
    let long = "a".repeat(8_001);
    for (guard, said) in [
        (json!("git push"), shape),
        (json!(["git push"]), shape),
        (json!([{"holds": ["git push"]}]), shape),
        // A misspelled field would stop what its writer allowed.
        (json!([{"step": "git push", "unles": ["--dry-run"]}]), shape),
        (
            json!(vec![json!({"step": "git push"}); 9]),
            "guard has 9 entries",
        ),
        (json!([{ "step": long }]), "guard has 8001 characters"),
    ] {
        let fresh = Store::new();
        let out = fresh.apply("bad.json", &with_guard(&document, &id, Some(&guard)));
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(all.contains(said), "{guard}: {all}");
        assert_eq!(fresh.value(&["search"])["memories"], json!([]), "{guard}");
    }
    let unsettled = json!([{"step": "git push", "holds": ["git pull"], "passes": ["git push"]}]);
    let fresh = Store::new();
    fresh.import(
        "unsettled.json",
        &with_guard(&document, &id, Some(&unsettled)),
    );
    assert_eq!(fresh.guard(&id), Some(unsettled));
}

/// Another program may write the column, and the store checks only that it
/// is a list. A guard nobody can read, or that is larger than one may be,
/// costs the guard: the memory and every other one stay readable, what an
/// export holds an import takes, and the next guard replaces it.
#[test]
fn an_unreadable_guard_costs_no_memory() {
    let s = Store::new();
    let id = s.stored("Never delete a customer");
    let other = s.stored("Indent with tabs");
    let many = json!(vec![json!({"step": "crm delete"}); 9]).to_string();
    let long = json!([{"step": "crm delete", "holds": ["x".repeat(8_001)]}]).to_string();
    let later = r#"[{"step":"crm delete","later":true}]"#;
    for bad in ["[1]", later, &many, &long] {
        Connection::open(&s.db)
            .unwrap()
            .execute("UPDATE memories SET guard=?2 WHERE id=?1", [&id, bad])
            .unwrap();
        assert_eq!(s.guard(&id), None, "{bad}");
        assert_eq!(s.guard(&other), None);
        for args in [&["search"][..], &["index"], &["review"], &["reindex"]] {
            let out = s.run(args);
            assert!(out.status.success(), "{args:?} with {bad}: {out:?}");
        }
        s.value(&["update", &id, "--reason", "Their invoices go with them"]);
        let export = s.export();
        let elsewhere = Store::new().import("all.json", &export);
        assert_eq!(elsewhere["added"]["confirmed"], 2, "{bad}: {elsewhere}");
        s.import("guard.json", &with_guard(&export, &id, Some(&crm())));
        assert_eq!(s.guard(&id), Some(crm()), "{bad}");
    }
}
