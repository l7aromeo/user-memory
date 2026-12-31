#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

//! A memory's guard (#371), through the real binary: what `record` and
//! `update` take and refuse, and how the store, history, merges, export
//! and import carry it.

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
    collections::BTreeSet,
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

    fn serve(&self) -> Serve {
        let mut serve = self.command(&["serve"]);
        serve.current_dir(self.root.path());
        Serve::spawn(serve)
    }

    /// Memory `id` as `read` shows it.
    fn read(&self, id: &str) -> Value {
        self.value(&["read", id, "--status", "all"])["memories"][0].clone()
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

    /// What doctor says of the store alone, as in the server's container,
    /// where nothing else is installed.
    fn doctor(&self) -> String {
        let out = self.run(&["doctor"]);
        [out.stdout, out.stderr]
            .map(|text| String::from_utf8(text).unwrap())
            .concat()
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
/// export holds an import takes, doctor names the memory and what is wrong,
/// and the next guard replaces it.
#[test]
fn an_unreadable_guard_costs_no_memory() {
    let s = Store::new();
    let id = s.stored("Never delete a customer");
    let other = s.stored("Indent with tabs");
    let many = json!(vec![json!({"step": "crm delete"}); 9]).to_string();
    let long = json!([{"step": "crm delete", "holds": ["x".repeat(8_001)]}]).to_string();
    let later = r#"[{"step":"crm delete","later":true}]"#;
    for (bad, why) in [
        ("[1]", "it isn't a list of guard entries"),
        (later, "it isn't a list of guard entries"),
        (&many, "guard has 9 entries, and at most 8 are kept"),
        (
            &long,
            "guard has 8011 characters, and at most 8000 are kept",
        ),
    ] {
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
        let named = format!("Action needed: Guards: the guard of memory {id} can't be used ({why}");
        assert!(s.doctor().contains(&named), "{bad}: {}", s.doctor());
        let export = s.export();
        let elsewhere = Store::new().import("all.json", &export);
        assert_eq!(elsewhere["added"]["confirmed"], 2, "{bad}: {elsewhere}");
        s.import("guard.json", &with_guard(&export, &id, Some(&crm())));
        assert_eq!(s.guard(&id), Some(crm()), "{bad}");
        assert!(!s.doctor().contains("Guards:"), "{}", s.doctor());
    }
}

/// The rule the guards below are for, as a tool call records it.
fn crm_rule(guard: Option<Value>) -> Value {
    let mut rule = json!({
        "type": "constraint", "category": "crm", "scope": "global",
        "title": "Never delete a customer", "content": "Never delete a customer in the CRM.",
        "origin": "chat/a", "user_confirmed": true
    });
    if let Some(guard) = guard {
        rule["guard"] = guard;
    }
    rule
}

/// A guard on `step` that stops `holds`.
fn guard_on(step: &str, holds: &[&str]) -> Value {
    json!([{
        "step": step,
        "holds": holds,
        "passes": ["crm get 41", "crm list", "mail delete 7"]
    }])
}

/// A rule is kept with the guard it comes with. A guard that gets its own
/// examples wrong costs the guard, never the rule: the reply names what is
/// wrong and the call that corrects it, and that call works.
#[test]
fn a_faulty_guard_never_loses_the_rule_it_came_with() {
    let good = guard_on("crm delete", &["crm delete 41"]);
    let s = Store::new();
    let mut serve = s.serve();
    let out = serve.call("record", crm_rule(Some(good.clone())));
    assert_eq!(out["stored"], true, "{out}");
    assert_eq!(out["guard"], json!({"kept": true, "entries": 1}));
    assert_eq!(s.guard(out["id"].as_str().unwrap()), Some(good.clone()));
    serve.close();

    let s = Store::new();
    let mut serve = s.serve();
    let faulty = json!([
        {"step": "crm remove", "holds": ["crm delete 41"], "passes": ["crm get 41", "crm list", "crm add"]},
        {"step": "crm", "holds": ["crm delete 41"], "passes": ["crm get 41", "crm list", "crm add"]}
    ]);
    let out = serve.call("record", crm_rule(Some(faulty)));
    assert_eq!(out["stored"], true, "{out}");
    assert_eq!(out["guard"]["kept"], false, "{out}");
    let refused = out["guard"]["refused"].as_array().unwrap();
    assert_eq!(refused.len(), 2, "each entry says its own: {out}");
    assert!(refused[0].as_str().unwrap().contains("`remove`"), "{out}");
    let next = out["guard"]["next"].as_str().unwrap();
    assert!(
        next.contains("call update with memory_id and guard alone"),
        "{out}"
    );
    let id = out["id"].as_str().unwrap().to_owned();
    assert_eq!(s.guard(&id), None);

    let out = serve.call("update", json!({"memory_id": id, "guard": good}));
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.guard(&id), Some(good));
    serve.close();
}

/// Recorded once more from the same conversation with the guard the first
/// reply asked for, a rule is one memory with that guard.
#[test]
fn a_rule_recorded_again_with_its_guard_stays_one_memory() {
    let s = Store::new();
    let mut serve = s.serve();
    let first = serve.call("record", crm_rule(None));
    let good = guard_on("crm delete", &["crm delete 41"]);
    let again = serve.call("record", crm_rule(Some(good.clone())));
    assert_eq!(again["id"], first["id"], "{again}");
    assert_eq!(again["duplicate"], true, "{again}");
    assert_eq!(s.guard(first["id"].as_str().unwrap()), Some(good));
    serve.close();
}

/// A guard is the agent's reading of the rule: it is set with no word of
/// the user's, for a global rule too, and leaves everything the user said,
/// who said it and how often. Beside any other change the flag is needed,
/// and with a history to drop it is a removal, which needs it as well.
#[test]
fn a_guard_alone_needs_no_yes_and_changes_nothing_the_user_said() {
    let s = Store::new();
    let mut serve = s.serve();
    let rule = serve.call("record", crm_rule(None))["id"].clone();
    let note = serve.call("record", json!({
        "type": "lesson", "category": "crm", "scope": "project", "project": "acme",
        "title": "The CRM drops notes on a merge", "content": "A merge drops the notes of both customers.",
        "source": "observed", "evidence": "Seen twice", "origin": "chat/a"
    }))["id"].clone();
    for id in [&rule, &note] {
        let before = s.read(id.as_str().unwrap());
        for guard in [guard_on("crm merge", &["crm merge 41 42"]), json!([])] {
            // Only the note may forget a step its guard named.
            if guard == json!([]) && *id == rule {
                continue;
            }
            let out = serve.call(
                "update",
                json!({"memory_id": id, "guard": guard, "origin": "chat/b"}),
            );
            assert_eq!(out["updated"], true, "{out}");
            let mut after = s.read(id.as_str().unwrap());
            assert_eq!(after["guard"], guard);
            let fields = after.as_object_mut().unwrap();
            fields.remove("guard");
            fields.insert("updated_at".to_owned(), before["updated_at"].clone());
            assert_eq!(after, before);
        }
    }
    // It stops what the stored one stops, so only the flag is missing.
    let guard = guard_on("crm merge", &["crm merge 41 42"]);
    for more in [
        json!({"title": "No deletes"}),
        json!({"content": "Deletes are fine."}),
        json!({"applies_to": [{"command": "crm"}]}),
        json!({"drop_history": true}),
    ] {
        let mut call = json!({"memory_id": rule, "guard": guard});
        let fields = more.as_object().unwrap().clone();
        call.as_object_mut().unwrap().extend(fields);
        let out = serve.call("update", call);
        assert_eq!(out["updated"], false, "{more}: {out}");
        let reason = out["reason"].as_str().unwrap();
        assert!(reason.contains("user_confirmed"), "{more}: {out}");
    }
    serve.close();
}

/// A step known to break the user's rule stays stopped by every later
/// guard: one that stops it unasked gets it as an example, one that lets it
/// through is refused, as is "no step can show it". What the rule says can
/// change that, with the user's word. A guard on an agent's own note is the
/// agent's.
#[test]
fn a_known_break_is_never_let_through() {
    let s = Store::new();
    let mut serve = s.serve();
    let known = guard_on("crm delete", &["crm delete 41"]);
    let rule = serve.call("record", crm_rule(Some(known.clone())))["id"].clone();
    let id = rule.as_str().unwrap();

    let other = guard_on("crm purge", &["crm purge 41"]);
    for lets_through in [&other, &json!([])] {
        let out = serve.call("update", json!({"memory_id": rule, "guard": lets_through}));
        assert_eq!(out["updated"], false, "{out}");
        let reason = out["reason"].as_str().unwrap();
        assert!(
            reason.contains("\"crm delete 41\" is known to break this rule"),
            "{out}"
        );
        assert!(reason.contains("change what the rule says"), "{out}");
        assert_eq!(s.guard(id), Some(known.clone()));
    }
    // Said with the flag alone, it is no change of the rule.
    let out = serve.call(
        "update",
        json!({"memory_id": rule, "guard": other, "user_confirmed": true}),
    );
    assert_eq!(out["updated"], false, "{out}");

    let wider = guard_on("crm <verb> 41", &["crm purge 41"]);
    let wider = {
        let mut wider = wider;
        wider[0]["unless"] = json!(["get"]);
        wider
    };
    let out = serve.call("update", json!({"memory_id": rule, "guard": wider}));
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(out["guard"]["also_holds"], json!(["crm delete 41"]));
    assert_eq!(
        s.guard(id).unwrap()[0]["holds"],
        json!(["crm purge 41", "crm delete 41"])
    );

    let out = serve.call("update", json!({
        "memory_id": rule, "guard": other, "user_confirmed": true,
        "title": "Never purge a customer", "content": "Never purge a customer in the CRM; a delete is fine."
    }));
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.guard(id), Some(other.clone()));
    // A change of what doesn't say the rule keeps the guard.
    let out = serve.call(
        "update",
        json!({
            "memory_id": rule, "user_confirmed": true, "reason": "Their invoices go with them"
        }),
    );
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(out.get("guard"), None, "it still fits: {out}");
    assert_eq!(s.guard(id), Some(other));
    serve.close();
}

/// A rule turned around by the user keeps the guard of its old text, which
/// now stops what is allowed. The reply says so, and the guard that takes
/// its place owes the old one nothing. The new one then binds as any does.
#[test]
fn a_guard_older_than_its_text_is_named_and_gives_way() {
    for change in [
        json!({"content": "Delete a customer in the CRM; never archive one."}),
        json!({"context": "In the training CRM only"}),
    ] {
        let s = Store::new();
        let mut serve = s.serve();
        let known = guard_on("crm delete", &["crm delete 41"]);
        let id = serve.call("record", crm_rule(Some(known.clone())))["id"].clone();
        let mut call = json!({"memory_id": id, "user_confirmed": true});
        let fields = change.as_object().unwrap().clone();
        call.as_object_mut().unwrap().extend(fields);
        let out = serve.call("update", call);
        assert_eq!(out["updated"], true, "{change}: {out}");
        assert_eq!(out["guard"]["kept"], true, "{out}");
        assert_eq!(out["guard"]["entries"], 1, "{out}");
        let next = out["guard"]["next"].as_str().unwrap();
        assert!(
            next.contains("call update with memory_id and guard alone"),
            "{out}"
        );
        assert_eq!(s.guard(id.as_str().unwrap()), Some(known.clone()));
        // Another change in between leaves it the older one.
        serve.call(
            "update",
            json!({"memory_id": id, "reason": "Their invoices", "user_confirmed": true}),
        );

        let archive = guard_on("crm archive", &["crm archive 41"]);
        let out = serve.call("update", json!({"memory_id": id, "guard": archive}));
        assert_eq!(out["updated"], true, "{change}: {out}");
        assert_eq!(out["guard"].get("also_holds"), None, "{out}");
        let out = serve.call("update", json!({"memory_id": id, "guard": known}));
        assert_eq!(out["updated"], false, "{out}");
        serve.close();
    }
}

/// A guard is as old in the store it is restored to, and another store's
/// history of the memory says nothing of a guard given since.
#[test]
fn an_import_keeps_how_old_a_guard_is() {
    let s = Store::new();
    let known = guard_on("crm delete", &["crm delete 41"]);
    let archive = guard_on("crm archive", &["crm archive 41"]);
    let id = s.value(&[
        "record",
        "--type",
        "constraint",
        "--category",
        "crm",
        "--scope",
        "global",
        "--title",
        "No deletes",
        "--content",
        "Never delete a customer.",
        "--guard",
        &known.to_string(),
    ])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    s.value(&[
        "update",
        &id,
        "--content",
        "Delete a customer; never archive one.",
    ]);
    let older = s.export();

    let restored = Store::new();
    restored.import("older.json", &older);
    let out = restored.value(&["update", &id, "--guard", &archive.to_string()]);
    assert_eq!(out["updated"], true, "{out}");

    // Its events come after the guard's own, and are older.
    let newer = Store::new();
    let mut plain = older.clone();
    plain.as_object_mut().unwrap().remove("history");
    newer.import("plain.json", &with_guard(&plain, &id, None));
    newer.value(&["update", &id, "--guard", &archive.to_string()]);
    let mut before = with_guard(&older, &id, Some(&archive));
    for event in before["history"].as_array_mut().unwrap() {
        event["at"] = json!("2026-01-01 00:00:00");
        event["last_at"] = json!("2026-01-01 00:00:00");
    }
    newer.import("history.json", &before);
    let out = newer.run(&["update", &id, "--guard", &known.to_string()]);
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("is known to break this rule"), "{out}");
}

/// A history dropped to be rid of something leaves the guard's examples,
/// and only the reply says so.
#[test]
fn a_dropped_history_names_the_guard_it_leaves() {
    let s = Store::new();
    let mut serve = s.serve();
    let known = guard_on("crm delete", &["crm delete 41"]);
    let id = serve.call("record", crm_rule(Some(known)))["id"].clone();
    let call = json!({"memory_id": id, "drop_history": true, "user_confirmed": true});
    let out = serve.call("update", call.clone());
    let next = out["guard"]["next"].as_str().unwrap();
    assert!(next.contains("may hold what you dropped"), "{out}");
    assert!(
        next.contains("memory_id, drop_history, user_confirmed"),
        "{out}"
    );
    // The call it names works.
    let mut call = call;
    call["guard"] = guard_on("crm delete", &["crm delete 7"]);
    let out = serve.call("update", call.clone());
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.guard(id.as_str().unwrap()), Some(call["guard"].clone()));
    serve.close();
}

/// What frees a guard of the breaks known so far: another context, or a
/// history dropped with the user's word, since what was sensitive may stand
/// in an example.
#[test]
fn another_context_or_a_dropped_history_starts_a_guard_afresh() {
    for change in [
        json!({"context": "In the training CRM only"}),
        json!({"drop_history": true}),
    ] {
        let s = Store::new();
        let mut serve = s.serve();
        let known = guard_on("crm delete", &["crm delete 41"]);
        let id = serve.call("record", crm_rule(Some(known)))["id"].clone();
        let mut call = json!({"memory_id": id, "guard": [], "user_confirmed": true});
        let fields = change.as_object().unwrap().clone();
        call.as_object_mut().unwrap().extend(fields);
        let out = serve.call("update", call);
        assert_eq!(out["updated"], true, "{change}: {out}");
        assert_eq!(s.guard(id.as_str().unwrap()), Some(json!([])));
        serve.close();
    }
}

/// A guard puts no superseded rule in force again, which is the user's to
/// do, even once the rule that replaced it is gone.
#[test]
fn a_guard_brings_no_superseded_rule_back() {
    let s = Store::new();
    let mut serve = s.serve();
    let old = serve.call("record", crm_rule(None))["id"].clone();
    let mut new = crm_rule(None);
    new["title"] = json!("Ask before a delete in the CRM");
    new["content"] = json!("Ask before a delete in the CRM.");
    new["supersedes"] = json!([old]);
    let new = serve.call("record", new)["id"].clone();
    let guard = guard_on("crm delete", &["crm delete 41"]);
    let mut refused = |why: &str| {
        let out = serve.call("update", json!({"memory_id": old, "guard": guard}));
        assert_eq!(out["updated"], false, "{out}");
        assert!(out["reason"].as_str().unwrap().contains(why), "{out}");
        let read = s.read(old.as_str().unwrap());
        assert_eq!(read["status"], "superseded");
        assert_eq!(read.get("guard"), None);
    };
    refused("correct the memory that replaced it");
    s.value(&["forget", new.as_str().unwrap()]);
    refused("user_confirmed");
    serve.close();
}

/// A merge keeps every entry of the memories it takes the place of. A
/// guard given with it stops what theirs name, or the merge is refused and
/// changes nothing; superseding alone takes only what is given.
#[test]
fn a_merge_keeps_the_guards_of_what_it_merges() {
    let s = Store::new();
    let mut serve = s.serve();
    let mut ids = Vec::new();
    for (title, step) in [
        ("Never delete a customer", "crm delete"),
        ("Never purge a customer", "crm purge"),
    ] {
        let mut rule = crm_rule(Some(guard_on(step, &[&format!("{step} 41")])));
        rule["title"] = json!(title);
        rule["content"] = json!(format!("{title}."));
        rule["distinct_from"] = json!(ids);
        let out = serve.call("record", rule);
        assert_eq!(out["stored"], true, "{out}");
        ids.push(out["id"].clone());
    }
    let mut merge = crm_rule(None);
    merge["title"] = json!("Never delete or purge a customer");
    merge["content"] = json!("Never delete or purge a customer.");
    merge["supersedes"] = json!(ids);
    merge["merge"] = json!(true);

    let mut narrow = merge.clone();
    narrow["guard"] = guard_on("crm purge", &["crm purge 41"]);
    let out = serve.call("record", narrow);
    assert_eq!(out["stored"], false, "{out}");
    let reason = out["reason"].as_str().unwrap();
    assert!(reason.contains("\"crm delete 41\" is known"), "{out}");
    assert!(
        reason.contains("Give one guard for the merged rule"),
        "{out}"
    );
    assert_eq!(s.read(ids[0].as_str().unwrap())["status"], "confirmed");

    // One whose text the user has changed since is left out.
    let archived = serve.call(
        "record",
        json!({
            "memory_type": "constraint", "category": "crm", "scope": "global",
            "title": "Never archive a customer", "content": "Never archive a customer.",
            "source": "explicit", "user_confirmed": true, "distinct_from": ids,
            "guard": guard_on("crm archive", &["crm archive 41"])
        }),
    )["id"]
        .clone();
    let out = serve.call(
        "update",
        json!({"memory_id": archived, "content": "Archive a customer, never delete one.", "user_confirmed": true}),
    );
    assert_eq!(out["updated"], true, "{out}");
    merge["supersedes"].as_array_mut().unwrap().push(archived);

    let out = serve.call("record", merge);
    assert_eq!(out["stored"], true, "{out}");
    let merged = s.guard(out["id"].as_str().unwrap()).unwrap();
    let entries = merged.as_array().unwrap().iter();
    let steps: BTreeSet<&str> = entries.map(|e| e["step"].as_str().unwrap()).collect();
    assert_eq!(steps, BTreeSet::from(["crm delete", "crm purge"]));

    let mut changed_mind = crm_rule(None);
    changed_mind["title"] = json!("Ask before a delete in the CRM");
    changed_mind["content"] = json!("Ask before a delete in the CRM.");
    changed_mind["supersedes"] = json!([out["id"]]);
    let out = serve.call("record", changed_mind);
    assert_eq!(out["stored"], true, "{out}");
    assert_eq!(s.guard(out["id"].as_str().unwrap()), None);
    serve.close();
}

/// A restatement names the memory as it is, so another guard on it is
/// refused with where it goes.
#[test]
fn a_restatement_takes_no_other_guard() {
    let s = Store::new();
    let mut serve = s.serve();
    let guard = guard_on("crm delete", &["crm delete 41"]);
    let id = serve.call("record", crm_rule(Some(guard.clone())))["id"].clone();
    for (given, stored) in [(Some(guard), true), (None, true), (Some(json!([])), false)] {
        let mut again = crm_rule(given);
        again["confirms"] = id.clone();
        again["origin"] = json!("chat/b");
        let out = serve.call("record", again);
        assert_eq!(out["stored"], stored, "{out}");
        if !stored {
            assert!(
                out["reason"]
                    .as_str()
                    .unwrap()
                    .contains("change it with update"),
                "{out}"
            );
        }
    }
    serve.close();
}

/// The command line takes the same JSON, and says what it takes when it is
/// something else.
#[test]
fn the_command_line_takes_a_guard_as_json() {
    let s = Store::new();
    let id = s.stored("Never delete a customer");
    let guard = guard_on("crm delete", &["crm delete 41"]);
    s.value(&["update", &id, "--guard", &guard.to_string()]);
    assert_eq!(s.guard(&id), Some(guard));
    for bad in [
        "crm delete",
        r#"[{"step":"crm delete","unles":["--dry-run"]}]"#,
    ] {
        let out = s.run(&["update", &id, "--guard", bad]);
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains("guard must be a list of entries"), "{said}");
    }
}
