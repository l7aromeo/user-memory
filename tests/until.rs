#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

//! Conditions, through the real binary: what `record` and `update` take as
//! `until`, how each kind is checked, and the words that say so.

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

    /// The command in the user's zone for these tests, UTC+7 all year.
    fn in_jakarta(&self, args: &[&str]) -> Value {
        let out = self.command(args).env("TZ", ZONE).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The stored condition of memory `id`: kind, value and project.
    fn stored(&self, id: &str) -> (String, String, String) {
        Connection::open(&self.db)
            .unwrap()
            .query_row(
                "SELECT until_kind,until_value,until_project FROM memories WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }

    /// Memory `id` as `read` shows it.
    fn read(&self, id: &str) -> Value {
        self.value(&["read", id, "--status", "all"])["memories"][0].clone()
    }

    fn serve(&self) -> Serve {
        let mut serve = self.command(&["serve"]);
        serve.env("TZ", ZONE).current_dir(self.root.path());
        Serve::spawn(serve)
    }

    fn help(&self, command: &str) -> String {
        String::from_utf8(self.run(&[command, "--help"]).stdout).unwrap()
    }

    /// A global rule's `record` arguments, followed by `extra`.
    fn record(&self, extra: &[&str]) -> Value {
        let mut args = vec![
            "record",
            "--type",
            "preference",
            "--category",
            "workflow",
            "--scope",
            "global",
            "--title",
            "Push the release branch without asking",
            "--content",
            "Push the release branch without asking.",
        ];
        args.extend_from_slice(extra);
        self.value(&args)
    }
}

/// A zone without daylight saving time, so its days end at 17:00 UTC.
const ZONE: &str = "Asia/Jakarta";

/// Today in [`ZONE`], and the stored instant it ends at: the next local
/// midnight, in UTC.
fn today_in_zone() -> (String, String) {
    let zone = jiff::tz::TimeZone::get(ZONE).unwrap();
    let today = jiff::Timestamp::now().to_zoned_datetime(zone).date();
    let end = format!("{}T17:00:00Z", today);
    (today.to_string(), end)
}

const TWO_KINDS: &str = "until names one kind of condition: a date, a tag or a text";

/// Each flag's help says what it does, so `--help` alone is enough to use
/// it; the texts are pinned here as the docs quote them.
#[test]
fn each_condition_flag_says_what_it_does() {
    let s = Store::new();
    let flags = [
        (
            "--until-date <DATE>",
            "End the memory after this day, YYYY-MM-DD, at the end of that day in your time zone; or at an RFC 3339 time with its offset. Give one of --until-date, --until-tag or --until-text.",
        ),
        (
            "--until-tag <TAG>",
            "End the memory when a checkout of the project has this tag: the literal name, such as v0.10.0, never a pattern.",
        ),
        (
            "--until-project <PROJECT>",
            "With --until-tag: the project whose tags count. A project memory defaults to its own; a global memory must name one.",
        ),
        (
            "--until-text <TEXT>",
            "End the memory when this happens, at most 120 characters, such as \"the parser's fix ships\".",
        ),
    ];
    for command in ["record", "update"] {
        let help = s.help(command);
        for (flag, text) in flags {
            assert!(help.contains(flag), "{command}: {flag}\n{help}");
            assert!(help.contains(text), "{command}: {text}\n{help}");
        }
    }
    let update = s.help("update");
    for (flag, text) in [
        (
            "--no-until",
            "Clear the memory's condition, so it holds until changed; reopens it if it had ended.",
        ),
        (
            "--ended <EVIDENCE>",
            "End the memory's text condition, with the evidence that it happened: what was done and seen, at most 2,000 characters.",
        ),
    ] {
        assert!(update.contains(flag), "{flag}\n{update}");
        assert!(update.contains(text), "{text}\n{update}");
    }
    let record = s.help("record");
    assert!(!record.contains("--no-until"), "{record}");
    assert!(!record.contains("--ended"), "{record}");
}

/// A condition is one kind: two in one call are refused, whichever two,
/// and nothing is stored.
#[test]
fn two_kinds_in_one_call_are_refused() {
    let s = Store::new();
    for pair in [
        ["--until-date", "2099-01-01", "--until-tag", "v1.0.0"],
        ["--until-date", "2099-01-01", "--until-text", "it ships"],
        ["--until-tag", "v1.0.0", "--until-text", "it ships"],
    ] {
        let out = s.record(&pair);
        assert_eq!(out["stored"], false, "{pair:?}: {out}");
        assert_eq!(out["reason"], TWO_KINDS, "{pair:?}: {out}");
    }
    let out = s.run(&[
        "update",
        "00000000",
        "--no-until",
        "--until-date",
        "2099-01-01",
    ]);
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("the argument '--no-until' cannot be used with '--until-date <DATE>'"),
        "{stderr}"
    );
}

/// The refusals a condition can meet, each in its own words.
#[test]
fn a_condition_that_cannot_hold_is_refused_in_its_own_words() {
    let s = Store::new();
    let long = "x".repeat(121);
    for (extra, reason) in [
        (
            vec!["--until-tag", "v1.0.0"],
            "A global memory's tag condition names the project whose tags count".to_owned(),
        ),
        (
            vec!["--until-text", "it ships", "--until-project", "github.com/x/y"],
            "until's project goes with a tag: it names the project whose tags count".to_owned(),
        ),
        (
            vec!["--until-date", "2001-01-01"],
            "until's date has already passed, so this memory would end at once; give a later date"
                .to_owned(),
        ),
        (
            vec!["--until-date", "next friday"],
            "until's date is a day, such as 2026-11-20, which ends at the end of that day in your time zone, or an RFC 3339 time with its offset, such as 2026-11-20T18:00:00+07:00".to_owned(),
        ),
        (
            vec!["--until-tag", "v1.*", "--until-project", "github.com/x/y"],
            "until's tag \"v1.*\" is not a tag name: give the literal name, such as v0.10.0, never a pattern or a refs/ path".to_owned(),
        ),
        (
            vec!["--until-text", long.as_str()],
            "until's text has 121 characters; the limit is 120; say what has to happen in fewer words".to_owned(),
        ),
    ] {
        let out = s.record(&extra);
        assert_eq!(out["stored"], false, "{extra:?}: {out}");
        assert_eq!(out["reason"], reason.as_str(), "{extra:?}: {out}");
    }
}

/// Each kind is stored in its one form and echoed in the reply: a day as
/// the next local midnight in UTC ("for today" is today's date), a tag with
/// its project's key, a text cleaned. `read` shows the stored condition.
#[test]
fn each_kind_is_stored_and_echoed() {
    let s = Store::new();
    let (today, end) = today_in_zone();
    let out = s.in_jakarta(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--title",
        "Skip the changelog check today",
        "--content",
        "Skip the changelog check today.",
        "--until-date",
        &today,
    ]);
    let day = out["id"].as_str().unwrap().to_owned();
    // The day ends at the next midnight in the zone, which is today's date
    // at 17:00 UTC; a run that crosses midnight there sees the next day.
    let (now_today, now_end) = today_in_zone();
    assert!(
        out["until"] == format!("until end of {today} ({end})")
            || out["until"] == format!("until end of {now_today} ({now_end})"),
        "{out}"
    );
    assert_eq!(s.stored(&day), ("date".into(), end.clone(), String::new()));
    assert_eq!(s.read(&day)["until"], json!({"date": end}));

    let out = s.record(&[
        "--until-tag",
        "v3.0.0",
        "--until-project",
        "https://GitHub.com/Example/Tool.git",
    ]);
    let tag = out["id"].as_str().unwrap().to_owned();
    assert_eq!(
        out["until"],
        "until tag v3.0.0 exists in github.com/example/tool (not checked here)"
    );
    assert_eq!(
        s.stored(&tag),
        (
            "tag".into(),
            "v3.0.0".into(),
            "github.com/example/tool".into()
        )
    );
    assert_eq!(
        s.read(&tag)["until"],
        json!({"tag": "v3.0.0", "project": "github.com/example/tool"})
    );

    // A project memory's tag counts in its own project.
    let out = s.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "project",
        "--project",
        "github.com/example/app",
        "--title",
        "Pin the parser at 2.3",
        "--content",
        "Pin the parser at 2.3.",
        "--until-tag",
        "v0.10.0",
    ]);
    let own = out["id"].as_str().unwrap().to_owned();
    assert_eq!(
        s.stored(&own),
        (
            "tag".into(),
            "v0.10.0".into(),
            "github.com/example/app".into()
        )
    );

    let out = s.value(&[
        "record",
        "--category",
        "tooling",
        "--scope",
        "global",
        "--title",
        "Keep the empty-rows workaround",
        "--content",
        "Keep the empty-rows workaround.",
        "--until-text",
        "  the parser's fix\n for empty rows ships ",
    ]);
    let text = out["id"].as_str().unwrap().to_owned();
    assert_eq!(
        out["until"],
        "until an agent reports, with evidence, that the parser's fix for empty rows ships"
    );
    assert_eq!(s.stored(&text).0, "text");

    // A memory without a condition stores none and shows none.
    let out = s.value(&[
        "record",
        "--category",
        "tooling",
        "--scope",
        "global",
        "--title",
        "Use tabs",
        "--content",
        "Use tabs.",
    ]);
    let plain = out["id"].as_str().unwrap().to_owned();
    assert!(out.get("until").is_none(), "{out}");
    assert_eq!(
        s.stored(&plain),
        (String::new(), String::new(), String::new())
    );
    assert!(s.read(&plain).get("until").is_none());
}

/// update keeps a condition it doesn't name, replaces one it gives and
/// clears one with --no-until; a condition equal to another memory's is no
/// duplicate of a memory without one.
#[test]
fn update_keeps_replaces_and_clears_a_condition() {
    let s = Store::new();
    let id = s.record(&["--until-text", "the release is out"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = s.value(&["update", &id, "--title", "Push the release branch freely"]);
    assert_eq!(out["updated"], true, "{out}");
    assert!(out.get("until").is_none(), "{out}");
    assert_eq!(s.stored(&id).1, "the release is out");

    let out = s.value(&["update", &id, "--until-date", "2099-01-31T12:00:00+07:00"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(
        s.stored(&id),
        ("date".into(), "2099-01-31T05:00:00Z".into(), String::new())
    );

    let out = s.value(&["update", &id, "--no-until"]);
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(out["until"], Value::Null, "{out}");
    assert_eq!(s.stored(&id), (String::new(), String::new(), String::new()));

    // The same memory with and without a condition is two memories.
    let first = s.record(&[])["id"].as_str().unwrap().to_owned();
    let out = s.record(&[
        "--until-text",
        "the release is out",
        "--distinct-from",
        &first,
    ]);
    assert_eq!(out["stored"], true, "{out}");
    assert!(out.get("duplicate").is_none(), "{out}");
}

/// Said again with another condition is a change: confirms refuses it and
/// points to update; said again with the same one, or none, confirms.
#[test]
fn confirms_refuses_another_condition() {
    let s = Store::new();
    let id = s.record(&["--until-text", "the release is out"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = s.record(&["--confirms", &id, "--until-text", "the next release is out"]);
    assert_eq!(out["stored"], false, "{out}");
    assert_eq!(
        out["reason"],
        "until differs from the confirmed memory's condition; to change a memory's condition, update it"
    );
    for extra in [vec!["--until-text", "the release is out"], vec![]] {
        let mut args = vec!["--confirms", id.as_str()];
        args.extend(extra);
        let out = s.record(&args);
        assert_eq!(out["stored"], true, "{out}");
    }
}

/// Through the tools: a bare day ends in the zone serve runs in, null
/// clears a condition and an omitted until keeps it.
#[test]
fn the_tools_take_until_as_an_object_and_null_clears_it() {
    let s = Store::new();
    let mut serve = s.serve();
    let out = serve.call(
        "record",
        json!({"category":"workflow","scope":"global","title":"Merge on green CI","content":"Merge on green CI.","user_confirmed":true,"until":{"date":"2099-03-01"}}),
    );
    assert_eq!(out["stored"], true, "{out}");
    let id = out["id"].as_str().unwrap().to_owned();
    assert_eq!(
        out["until"],
        "until end of 2099-03-01 (2099-03-01T17:00:00Z)"
    );
    let out = serve.call(
        "record",
        json!({"category":"workflow","scope":"global","title":"Tag nightly builds","content":"Tag nightly builds.","user_confirmed":true,"until":{"date":"2099-03-01","text":"it ships"}}),
    );
    assert_eq!(out["reason"], TWO_KINDS, "{out}");
    let out = serve.call(
        "update",
        json!({"memory_id":id,"title":"Merge on green CI, no review","user_confirmed":true}),
    );
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.stored(&id).1, "2099-03-01T17:00:00Z");
    let out = serve.call(
        "update",
        json!({"memory_id":id,"until":null,"user_confirmed":true}),
    );
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(s.stored(&id).0, "");
    serve.close();
}

/// An agent ends a text condition on its own evidence through update's
/// `ended`: alone in the call, only on a text condition, once. A rule's
/// needs the user's yes. The end stales the patterns that cite the memory,
/// takes it out of force, and goes with the memory when it is forgotten;
/// the user's update reopens it.
#[test]
fn an_agent_ends_a_text_condition_on_its_evidence() {
    let s = Store::new();
    let mut serve = s.serve();
    let mut record = |title: &str, extra: Value| {
        let mut args = json!({"category":"builds","scope":"global","title":title,"content":format!("{title}."),"user_confirmed":true});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let out = serve.call("record", args);
        assert_eq!(out["stored"], true, "{out}");
        out["id"].as_str().unwrap().to_owned()
    };
    let fact = record(
        "The slow tests are skipped",
        json!({"type":"fact","until":{"text":"the parser ships"}}),
    );
    let rule = record(
        "Pin the parser at 2.3",
        json!({"type":"preference","until":{"text":"the parser's fix ships"}}),
    );
    let dated = record(
        "Merge without review",
        json!({"type":"fact","until":{"date":"2099-01-01T00:00:00Z"}}),
    );
    let tagged = record(
        "Hold the release notes",
        json!({"type":"fact","until":{"tag":"v2.0.0","project":"github.com/example/app"}}),
    );
    let plain = record("Build with make", json!({"type":"fact"}));
    let other = record("Tests run on Linux", json!({"type":"fact"}));
    let pattern = serve.call(
        "record",
        json!({"category":"builds","scope":"global","title":"Keeps the build fast","content":"Keeps the build fast.","source":"inferred","evidence_ids":[fact, other],"user_confirmed":true}),
    );
    assert_eq!(pattern["stored"], true, "{pattern}");
    let pattern = pattern["id"].as_str().unwrap().to_owned();
    let evidence = "ran `cargo update -p parser`: 2.4.1 installed, the empty-rows test passes";
    let end = |serve: &mut Serve, id: &str, extra: Value| {
        let mut args = json!({"memory_id":id,"ended":evidence});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serve.call("update", args)
    };

    for (id, extra, reason) in [
        (
            &fact,
            json!({"title":"Slow tests skipped"}),
            "ended goes alone, with only the memory and origin; make other changes in their own update",
        ),
        (
            &fact,
            json!({"until":null}),
            "ended goes alone, with only the memory and origin; make other changes in their own update",
        ),
        (
            &fact,
            json!({"ended":"  "}),
            "ended needs the evidence: what you did and saw that shows the condition happened",
        ),
        (
            &plain,
            json!({}),
            "That memory has no condition; it holds until the user changes or forgets it",
        ),
        (
            &dated,
            json!({}),
            "That memory's condition is a date, which ends on its own; to end it sooner, update its until with the user's yes",
        ),
        (
            &tagged,
            json!({}),
            "That memory's condition is a tag, which ends when a checkout of its project has the tag; to end it sooner, update its until with the user's yes",
        ),
        (
            &rule,
            json!({}),
            "This app can't show the user a question, so this rule still holds. Ask the user once whether its condition is met, and call again with user_confirmed when they say yes.",
        ),
    ] {
        let out = end(&mut serve, id, extra.clone());
        assert_eq!(out["updated"], false, "{extra}: {out}");
        assert_eq!(out["reason"], reason, "{extra}: {out}");
    }
    let out = end(&mut serve, &fact, json!({"ended":"x".repeat(2001)}));
    assert_eq!(
        out["reason"],
        "ended has 2001 characters; the limit is 2000; shorten it"
    );
    let ends = || -> i64 {
        Connection::open(&s.db)
            .unwrap()
            .query_row("SELECT count(*) FROM memory_ended", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(ends(), 0, "a refused end wrote a record");

    // A non-rule ends on the agent's evidence alone, with no yes.
    let out = end(&mut serve, &fact, json!({"origin":"chat/agent"}));
    assert_eq!(out, json!({"updated":true,"id":fact,"ended":true}));
    let stored: (String, String, String) = Connection::open(&s.db)
        .unwrap()
        .query_row(
            "SELECT how,evidence,origin FROM memory_ended WHERE memory_id=?1",
            [&fact],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        ("evidence".into(), evidence.into(), "chat/agent".into())
    );
    assert_eq!(s.read(&pattern)["status"], "stale");
    let index = |serve: &mut Serve| {
        serve.ask("tools/call", json!({"name":"index","arguments":{}}))["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let shown = index(&mut serve);
    assert!(!shown.contains(&fact[..8]), "{shown}");
    // The first end stands.
    let out = end(&mut serve, &fact, json!({}));
    assert_eq!(
        out["reason"],
        "That memory's condition has already ended; the first end stands"
    );
    // A rule ends with the user's yes.
    let out = end(&mut serve, &rule, json!({"user_confirmed":true}));
    assert_eq!(out["updated"], true, "{out}");
    assert_eq!(ends(), 2);

    // The user's update reopens it: the end record goes and it is in force.
    let out = serve.call(
        "update",
        json!({"memory_id":fact,"until":null,"user_confirmed":true}),
    );
    assert_eq!(out["updated"], true, "{out}");
    let shown = index(&mut serve);
    assert!(shown.contains(&fact[..8]), "{shown}");
    assert_eq!(ends(), 1);
    // Forgetting the memory removes its end record with it.
    let out = serve.call("forget", json!({"memory_id":rule,"user_confirmed":true}));
    assert_eq!(out["deleted"], true, "{out}");
    assert_eq!(ends(), 0);
    serve.close();
}

/// An export carries each memory's condition and end (format 3); an import
/// keeps a date that has passed, merges ends as a union whatever
/// on_conflict says, takes the file's condition and end with use-file, and
/// its undo gives back the condition and the end it replaced.
#[test]
fn export_and_import_carry_conditions_and_ends() {
    let source = Store::new();
    let parser = source.record(&["--until-text", "the parser ships"])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let dated = source.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--title",
        "Merge without review this week",
        "--content",
        "Merge without review this week.",
        "--until-date",
        "2099-01-01T00:00:00Z",
    ])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let export = |store: &Store, name: &str| -> (PathBuf, Value) {
        let file = store.root.path().join(name);
        store.value(&["export", file.to_str().unwrap()]);
        let document = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        (file, document)
    };
    // A date that passes before the export travels as it was.
    Connection::open(&source.db)
        .unwrap()
        .execute(
            "UPDATE memories SET until_value='2001-01-01T00:00:00Z' WHERE id=?1",
            [&dated],
        )
        .unwrap();
    let (before_end, _) = export(&source, "before.json");
    let evidence = "ran the release recipe: parser 2.0 published";
    source.value(&[
        "update", &parser, "--ended", evidence, "--origin", "chat/end",
    ]);
    let (after_end, document) = export(&source, "after.json");
    assert_eq!(document["format_version"], 4);
    let memory = |id: &str| {
        document["memories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == id)
            .unwrap()
            .clone()
    };
    let exported = memory(&parser);
    assert_eq!(exported["until"], json!({"text":"the parser ships"}));
    assert_eq!(exported["ended"]["how"], "evidence");
    assert_eq!(exported["ended"]["evidence"], evidence);
    assert_eq!(exported["ended"]["origin"], "chat/end");
    assert_eq!(
        memory(&dated)["until"],
        json!({"date":"2001-01-01T00:00:00Z"})
    );
    assert!(memory(&dated).get("ended").is_none());

    let ends = |store: &Store| -> Vec<(String, String)> {
        let conn = Connection::open(&store.db).unwrap();
        let mut statement = conn
            .prepare("SELECT memory_id,evidence FROM memory_ended ORDER BY memory_id")
            .unwrap();
        statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let import = |store: &Store, file: &PathBuf, extra: &[&str]| {
        let mut args = vec!["import", file.to_str().unwrap()];
        args.extend_from_slice(extra);
        store.value(&args)
    };

    // A fresh store takes the conditions, the passed date and the end.
    let fresh = Store::new();
    let out = import(&fresh, &after_end, &["--apply"]);
    assert_eq!(out["applied"], true, "{out}");
    assert_eq!(out["ends_added"], 1, "{out}");
    assert_eq!(fresh.stored(&dated).1, "2001-01-01T00:00:00Z");
    assert_eq!(ends(&fresh), [(parser.clone(), evidence.to_owned())]);

    // A store holding the memory without its end gains the end alone: the
    // preview counts it, so the agent asks before applying.
    let behind = Store::new();
    import(&behind, &before_end, &["--apply"]);
    let out = import(&behind, &after_end, &[]);
    assert_eq!(out["ends_added"], 1, "{out}");
    assert!(out.get("next").is_some(), "{out}");
    import(
        &behind,
        &after_end,
        &["--apply", "--on-conflict", "keep-store"],
    );
    assert_eq!(ends(&behind), [(parser.clone(), evidence.to_owned())]);

    // Another condition here: keep-store keeps it and ignores the file's
    // end; use-file takes the file's condition and end, and its undo
    // gives back this store's condition and end.
    let other = Store::new();
    import(&other, &before_end, &["--apply"]);
    other.value(&["update", &parser, "--until-text", "the next parser ships"]);
    let own = "ran the parser's tests: 3.0 passes";
    other.value(&["update", &parser, "--ended", own]);
    let out = import(
        &other,
        &after_end,
        &["--apply", "--on-conflict", "keep-store"],
    );
    assert_eq!(out["ends_added"], 0, "{out}");
    assert_eq!(ends(&other), [(parser.clone(), own.to_owned())]);
    let out = import(
        &other,
        &after_end,
        &["--apply", "--on-conflict", "use-file"],
    );
    assert_eq!(out["ends_added"], 1, "{out}");
    assert_eq!(other.stored(&parser).1, "the parser ships");
    assert_eq!(ends(&other), [(parser.clone(), evidence.to_owned())]);
    let named = out["import"].as_str().unwrap().to_owned();
    let out = other.value(&["forget", "--import", &named]);
    assert_eq!(out["restored"], json!([parser]), "{out}");
    assert_eq!(other.stored(&parser).1, "the next parser ships");
    assert_eq!(ends(&other), [(parser.clone(), own.to_owned())]);
}

/// Read by id shows an ended memory marked `ended`, as a category read and
/// search do when asked for status ended or all; ended lists only those,
/// and a memory in force read by id under ended is excluded.
#[test]
fn read_and_search_show_what_ended() {
    let s = Store::new();
    let shown = s.record(&[])["id"].as_str().unwrap().to_owned();
    let record = |title: &str, until: &[&str]| {
        let mut args = vec![
            "record",
            "--category",
            "workflow",
            "--scope",
            "global",
            "--title",
            title,
            "--content",
            title,
        ];
        args.extend_from_slice(until);
        s.value(&args)["id"].as_str().unwrap().to_owned()
    };
    let ended = record(
        "Skip the slow release tests",
        &["--until-text", "the parser ships"],
    );
    let dated = record(
        "Merge release branches without review",
        &["--until-date", "2099-01-01T00:00:00Z"],
    );
    let evidence = "ran the release recipe: parser 2.0 published";
    s.value(&[
        "update", &ended, "--ended", evidence, "--origin", "chat/end",
    ]);
    Connection::open(&s.db)
        .unwrap()
        .execute(
            "UPDATE memories SET until_value='2001-01-01T00:00:00Z' WHERE id=?1",
            [&dated],
        )
        .unwrap();
    let ends = |out: &Value| -> Vec<(String, Value)> {
        let mut found: Vec<(String, Value)> = out["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["id"].as_str().unwrap().to_owned(), m["ended"].clone()))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    };
    let mut expected = vec![
        (
            ended.clone(),
            json!({"at": ends(&s.value(&["read", &ended]))[0].1["at"], "how":"evidence","evidence":evidence,"origin":"chat/end"}),
        ),
        (
            dated.clone(),
            json!({"at":"2001-01-01T00:00:00Z","how":"date"}),
        ),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let mut with_shown = expected.clone();
    with_shown.push((shown.clone(), Value::Null));
    with_shown.sort_by(|a, b| a.0.cmp(&b.0));

    // By id, under the default filter, each is shown and marked.
    assert_eq!(
        ends(&s.value(&["read", &ended, &dated, &shown])),
        with_shown
    );
    let read =
        |status: &str| ends(&s.value(&["read", "--category", "workflow", "--status", status]));
    assert_eq!(read("ended"), expected);
    assert_eq!(read("all"), with_shown);
    assert_eq!(read("active"), [(shown.clone(), Value::Null)]);
    let search =
        |status: &str| ends(&s.value(&["search", "release push branch tests", "--status", status]));
    assert_eq!(search("ended"), expected);
    assert_eq!(search("all"), with_shown);
    let out = s.value(&["read", &shown, "--status", "ended"]);
    assert_eq!(
        out["excluded"],
        json!([{"id": shown, "status": "confirmed"}])
    );
}

/// A project move carries the tag conditions that name the old key, so the
/// tags of the moved project still end them.
#[test]
fn a_project_move_carries_its_tag_conditions() {
    let s = Store::new();
    let global = s.record(&[
        "--until-tag",
        "v2.0.0",
        "--until-project",
        "github.com/example/old",
    ])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = s.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "project",
        "--project",
        "github.com/example/old",
        "--title",
        "Pin the parser at 2.3",
        "--content",
        "Pin the parser at 2.3.",
        "--until-tag",
        "v1.0.0",
    ]);
    let own = out["id"].as_str().unwrap().to_owned();
    let out = s.run(&[
        "project",
        "move",
        "github.com/example/old",
        "github.com/example/new",
    ]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(s.stored(&global).2, "github.com/example/new");
    assert_eq!(s.stored(&own).2, "github.com/example/new");
}

/// A memory out of force, by an end record or by a date that has passed,
/// is absent from every channel that shows memories in force, and still
/// readable by asking for every status.
#[test]
fn a_memory_out_of_force_is_shown_nowhere_in_force() {
    let s = Store::new();
    let shown = s.record(&[])["id"].as_str().unwrap().to_owned();
    let ended = s.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--title",
        "Skip the slow tests until the parser ships",
        "--content",
        "Skip the slow tests until the parser ships.",
        "--until-text",
        "the parser ships",
    ])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let dated = s.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--title",
        "Merge without review this week",
        "--content",
        "Merge without review this week.",
        "--until-date",
        "2099-01-01",
    ])["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let out = s.value(&[
        "update",
        &ended,
        "--ended",
        "ran the release recipe: v2.0.0 tagged",
    ]);
    assert_eq!(out["ended"], true, "{out}");
    // A date passes with no write; here it is moved into the past.
    let conn = Connection::open(&s.db).unwrap();
    conn.execute(
        "UPDATE memories SET until_value='2001-01-01T00:00:00Z' WHERE id=?1",
        [&dated],
    )
    .unwrap();
    drop(conn);
    let out_of_force = [
        ("ended", "Skip the slow tests", &ended),
        ("dated", "Merge without review", &dated),
    ];
    let text = |args: &[&str]| {
        let out = s.command(args).current_dir(s.root.path()).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for (channel, output) in [
        ("index", text(&["index"])),
        ("read", text(&["read", "--category", "workflow"])),
        (
            "search",
            text(&["search", "merge skip slow tests review push"]),
        ),
        ("session start", text(&["session-start"])),
    ] {
        assert!(
            output.contains("Push the release branch"),
            "{channel}: {output}"
        );
        for (what, title, id) in out_of_force {
            assert!(
                !output.contains(title),
                "{channel} shows the {what} memory: {output}"
            );
            assert!(
                !output.contains(&id[..8]),
                "{channel} names the {what} memory: {output}"
            );
        }
    }
    // Asked for by id with every status, each is still there.
    for (_, title, id) in out_of_force {
        let title_read = s.read(id)["title"].as_str().unwrap().to_owned();
        assert!(title_read.starts_with(title), "{title_read}");
    }
    assert_eq!(s.read(&shown)["status"], "confirmed");
    // A memory out of force is no target for a restatement.
    let out = s.value(&[
        "record",
        "--category",
        "workflow",
        "--scope",
        "global",
        "--title",
        "Skip the slow tests until the parser ships",
        "--content",
        "Skip the slow tests until the parser ships.",
        "--confirms",
        &ended,
    ]);
    assert_eq!(out["stored"], false, "{out}");
    assert_eq!(
        out["reason"],
        "That memory's condition has ended; to put it in force again, update it with the user's yes, giving a new until or clearing it"
    );
}

/// The functions and constants in src/ that read `memories` without the
/// test of "in force", each with why it reads every status. Every other
/// reader must name `LIVE`, `ACTIVE`, `live_memories` or the selection's
/// `condition`, so a new reader that shows memories can't forget the view.
const READS_EVERY_STATUS: &[(&str, &str)] = &[
    (
        "changes::schema",
        "the change counter's triggers, on every write",
    ),
    (
        "history::EVENTS",
        "the history's table and triggers, on every write",
    ),
    ("history::forgotten", "the history of forgotten memories"),
    (
        "ids::matching",
        "resolves an id or its first characters, which update and forget take for any memory",
    ),
    (
        "index::drain",
        "keeps the search keys in line with every memory; a search filters them",
    ),
    (
        "index::problems",
        "checks the search keys against every memory",
    ),
    (
        "index::rebuild",
        "rebuilds the search keys for every memory",
    ),
    ("index::reindex_with", "reindexes every memory"),
    (
        "index::similarities",
        "embeds the text of candidates a search already chose",
    ),
    ("migrate::memory_rows", "copies every memory for a backup"),
    ("migrate::titled", "a migration step"),
    ("migrate::V3_REBUILD", "a migration step"),
    ("migrate::to_v6", "a migration step"),
    ("migrate::to_v7", "a migration step"),
    ("migrate::to_v14", "a migration step"),
    (
        "targets::decline",
        "checks the targets of the memories the user named, ended or not",
    ),
    (
        "migrate::to_v18",
        "a migration step: its trigger clears a decline when any memory gets targets",
    ),
    (
        "migrate::to_v16",
        "a migration step: its triggers refuse a key any memory holds, ended or not",
    ),
    (
        "overview::render_listed",
        "whether the store holds any memory at all",
    ),
    (
        "rekey::PROJECT_MEMORIES",
        "counts every memory of a project for a move",
    ),
    (
        "review::review_with",
        "review lists stale memories beside active ones, in groups of its own",
    ),
    ("schema::compact_waiting", "store maintenance"),
    ("schema::get", "one memory by id, whatever its status"),
    (
        "schema::refusal",
        "counts the store's memories for a refusal's text",
    ),
    (
        "schema::SELECT",
        "the column list; each reader puts its own filter after it",
    ),
    (
        "similar::save_vector",
        "saves a vector for a memory that exists",
    ),
    ("transfer::entries", "exports every memory"),
    (
        "transfer::replace",
        "compares the stored condition of a memory an import replaces",
    ),
    (
        "vectors::CURRENT",
        "the vectors of every memory, which a search narrows to its candidates",
    ),
    ("vectors::STORED", "every stored vector, for its upkeep"),
    (
        "undo::forget_import",
        "undoes an import's memories, whatever their status",
    ),
    ("undo::plan", "plans an import's undo over its memories"),
    ("undo::touched", "an import's memories changed since"),
    (
        "usage::write_uses",
        "a session's use of any stored memory; what reads use goes through the view",
    ),
    (
        "write::ids_where",
        "the ids matching a condition its caller gives, such as ACTIVE",
    ),
    (
        "write::ORPHANED",
        "superseded memories whose replacement is gone, which forget revives",
    ),
];

/// Each function or top-level constant in src/, outside its tests, that
/// reads `memories`, and whether it names the test of "in force".
fn memory_readers() -> std::collections::BTreeMap<String, bool> {
    let reads = ["FROM memories", "JOIN memories", "{SELECT}"];
    // `delivered!` is the delivery index's condition, which holds `live!`.
    let live = [
        "LIVE",
        "live!(",
        "delivered!(",
        "live_memories",
        "ACTIVE",
        "condition(",
    ];
    let mut reading = std::collections::BTreeSet::new();
    let mut marked = std::collections::BTreeSet::new();
    let mut files = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(next) = files.pop() {
        if next.is_dir() {
            files.extend(std::fs::read_dir(next).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        if next.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&next).unwrap();
        let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let stem = next.file_stem().unwrap().to_str().unwrap().to_owned();
        let mut item: Option<String> = None;
        for line in code.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            // A top-level constant is its own item; a function starts one.
            let top = !line.starts_with(' ');
            let name_after = |word: &str| -> Option<String> {
                let at = trimmed.find(word)?;
                (at == 0 || trimmed[..at].ends_with(' ')).then(|| {
                    trimmed[at + word.len()..]
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect()
                })
            };
            if top && let Some(name) = name_after("const ") {
                item = Some(name);
            } else if let Some(name) = name_after("fn ") {
                item = Some(name);
            }
            let Some(name) = &item else { continue };
            let key = format!("{stem}::{name}");
            if reads.iter().any(|read| line.contains(read)) {
                reading.insert(key.clone());
            }
            if live.iter().any(|mark| line.contains(mark)) {
                marked.insert(key);
            }
        }
    }
    reading
        .into_iter()
        .map(|key| {
            let live = marked.contains(&key);
            (key, live)
        })
        .collect()
}

/// Every reader of `memories` either goes through the test of "in force"
/// or is listed with why it reads every status, and every listed one still
/// reads `memories` without it.
#[test]
fn every_reader_of_memories_goes_through_the_view_or_says_why_not() {
    let readers = memory_readers();
    let listed: std::collections::BTreeSet<&str> =
        READS_EVERY_STATUS.iter().map(|(name, _)| *name).collect();
    let unlisted: Vec<&String> = readers
        .iter()
        .filter(|(name, live)| !**live && !listed.contains(name.as_str()))
        .map(|(name, _)| name)
        .collect();
    assert!(
        unlisted.is_empty(),
        "these read memories without live_memories and aren't listed in READS_EVERY_STATUS: {unlisted:?}"
    );
    let stale: Vec<&&str> = listed
        .iter()
        .filter(|name| readers.get(**name) != Some(&false))
        .collect();
    assert!(
        stale.is_empty(),
        "READS_EVERY_STATUS lists what no longer reads memories without the view: {stale:?}"
    );
    for reader in [
        "selection::candidates",
        "similar::similar",
        "delivery::CANDIDATES",
        "delivery::CHANGED_CANDIDATES",
        "stamps::stamps_since",
    ] {
        assert_eq!(readers.get(reader), Some(&true), "{reader}: {readers:?}");
    }
}
