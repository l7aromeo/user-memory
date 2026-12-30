//! The question a tool call would ask, found before the call runs.
//!
//! An app that asks its user for permission before a tool call can put the
//! question there, so they are asked once. The call is rehearsed: it runs in
//! full inside its transaction, which is always rolled back, so the
//! question is the one the call itself would ask.

use super::{
    Consent, ImportMemories, Outcome, Question, import_named_with,
    until::Zone,
    write::{Forget, Record, Update, forget_with, record_with, update_with},
};
use anyhow::Result;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::path::Path;

/// The tools that can make, change or end a rule.
pub const ASKING_TOOLS: [&str; 4] = ["record", "update", "forget", "import"];

/// A call that may touch a rule, as far as its own fields tell.
pub enum Write {
    Record(Box<Record>),
    Update(Box<Update>),
    Forget(Forget),
    Import(ImportMemories),
}

impl Write {
    /// The call of `tool` with `arguments`; `None` for one that touches no
    /// rule whatever the store holds, or that its tool would not accept.
    pub fn of(tool: &str, arguments: &Value) -> Option<Self> {
        fn read<T: DeserializeOwned>(arguments: &Value) -> Option<T> {
            T::deserialize(arguments).ok()
        }
        match tool {
            "record" => read(arguments)
                .filter(|record: &Record| record.makes_rule() || !record.supersedes.is_empty())
                .map(|record| Self::Record(Box::new(record))),
            "update" => read(arguments).map(|update| Self::Update(Box::new(update))),
            "forget" => read(arguments).map(Self::Forget),
            // Without `apply` it is a preview.
            "import" => read(arguments)
                .filter(|import: &ImportMemories| import.apply)
                .map(Self::Import),
            _ => None,
        }
    }

    /// The question this call would ask on the store at `db`, which stays
    /// as it is. `None` when it asks nothing, or would be refused.
    pub fn question(self, db: &Path, zone: Zone) -> Result<Option<Question>> {
        let consent = Consent::Rehearsal;
        let outcome = match self {
            Self::Record(input) => record_with(db, *input, zone, consent),
            Self::Update(input) => update_with(db, *input, zone, consent),
            Self::Forget(input) => forget_with(db, input, zone, consent),
            Self::Import(input) => import_named_with(db, &input, zone, consent),
        }?;
        Ok(match outcome {
            Outcome::Ask(question) => Some(question),
            Outcome::Reply(_) => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{ExportMemories, export_named};
    use serde_json::json;
    use std::{collections::BTreeMap, path::PathBuf};

    /// Every row the store holds, and the files beside it but SQLite's own.
    fn all(db: &Path) -> (BTreeMap<String, Vec<String>>, Vec<PathBuf>) {
        let conn = rusqlite::Connection::open(db).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let rows = |table: &String| -> Vec<String> {
            let mut rows = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
            let columns = rows.column_count();
            rows.query_map([], |r| {
                (0..columns)
                    .map(|at| r.get::<_, rusqlite::types::Value>(at))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .map(|row| format!("{:?}", row.unwrap()))
            .collect()
        };
        let stored = tables.iter().map(|t| (t.clone(), rows(t))).collect();
        let mut files = Vec::new();
        let mut folders = vec![db.parent().unwrap().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if !path.to_string_lossy().contains("sqlite3-") {
                    files.push(path);
                }
            }
        }
        files.sort();
        (stored, files)
    }

    fn rule(title: &str, more: &Value) -> Value {
        let mut value = json!({"type":"preference","category":title,"title":title,"content":title,
            "scope":"global","user_confirmed":true});
        value
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        value
    }

    fn stored(db: &Path, input: &Value) -> Value {
        let input = serde_json::from_value(input.clone()).unwrap();
        crate::memory::record(db, input).unwrap()["id"].clone()
    }

    #[test]
    fn a_rehearsal_finds_the_calls_own_question_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("m.sqlite3");
        let session = json!({"origin":"claude:session/a"});
        let tabs = stored(&db, &rule("Always use tabs", &session));
        let lint = stored(
            &db,
            &rule(
                "Lint by hand",
                &json!({"until":{"text":"the linter is in"}}),
            ),
        );
        let fact = stored(
            &db,
            &rule(
                "The office is in Oslo",
                &json!({"type":"fact","origin":"claude:session/a"}),
            ),
        );
        stored(
            &db,
            &rule(
                "The build takes long",
                &json!({"type":"fact","origin":"claude:session/b"}),
            ),
        );
        let export: ExportMemories = serde_json::from_value(json!({"name":"all.json"})).unwrap();
        export_named(&db, &export).unwrap();
        crate::memory::update(
            &db,
            serde_json::from_value(json!({"memory_id":tabs,"title":"Tabs","user_confirmed":true}))
                .unwrap(),
        )
        .unwrap();
        let asks = [
            ("record", rule("Sign every commit", &json!({}))),
            (
                "record",
                rule("A note", &json!({"type":"fact","supersedes":[tabs]})),
            ),
            (
                "update",
                json!({"memory_id":tabs,"content":"Never use tabs"}),
            ),
            ("update", json!({"memory_id":tabs,"title":"Never use tabs"})),
            (
                "update",
                json!({"memory_id":lint,"ended":"`just lint` passed."}),
            ),
            ("forget", json!({"memory_id":tabs})),
            ("forget", json!({"origin":"claude:session/a"})),
            (
                "import",
                json!({"name":"all.json","apply":true,"on_conflict":"use-file"}),
            ),
        ];
        // Each asks nobody, and every one but the last few would write.
        let asks_nobody = [
            (
                "update",
                json!({"memory_id":fact,"content":"It is in Bergen","user_confirmed":true}),
            ),
            (
                "update",
                json!({"memory_id":tabs,"category":"layout","user_confirmed":true}),
            ),
            ("update", json!({"memory_id":tabs,"user_confirmed":true})),
            (
                "update",
                json!({"memory_id":tabs,"distinct_from":[lint],"user_confirmed":true}),
            ),
            ("forget", json!({"memory_id":fact,"user_confirmed":true})),
            // The call itself would copy the store first.
            (
                "forget",
                json!({"origin":"claude:session/b","user_confirmed":true}),
            ),
            (
                "record",
                rule(
                    "Tabs again",
                    &json!({"type":"lesson","source":"observed","evidence":"seen","supersedes":[fact]}),
                ),
            ),
            (
                "import",
                json!({"name":"all.json","apply":true,"user_confirmed":true}),
            ),
            ("update", json!({"memory_id":"ffffffff","title":"Gone"})),
            ("import", json!({"name":"none.json","apply":true})),
        ];
        let before = all(&db);
        for (tool, input) in &asks {
            let write = Write::of(tool, input).unwrap();
            let question = write.question(&db, Zone::Hosted).unwrap();
            let question = question.unwrap_or_else(|| panic!("{tool} {input}"));
            assert_eq!(all(&db), before, "{tool} {input}");
            // The same as the call asks: a yes given ahead counts for it.
            let app = Consent::App(None);
            let own = match Write::of(tool, input).unwrap() {
                Write::Record(input) => record_with(&db, *input, Zone::Hosted, app),
                Write::Update(input) => update_with(&db, *input, Zone::Hosted, app),
                Write::Forget(input) => forget_with(&db, input, Zone::Hosted, app),
                Write::Import(input) => import_named_with(&db, &input, Zone::Hosted, app),
            };
            let Outcome::Ask(own) = own.unwrap() else {
                panic!("{tool} {input}");
            };
            assert_eq!(question, own);
        }
        for (tool, input) in &asks_nobody {
            let question = Write::of(tool, input).unwrap().question(&db, Zone::Hosted);
            assert!(question.ok().flatten().is_none(), "{tool} {input}");
            assert_eq!(all(&db), before, "{tool} {input}");
        }
    }

    #[test]
    fn a_call_that_cannot_touch_a_rule_needs_no_store() {
        for (tool, input) in [
            ("record", rule("A lesson", &json!({"type":"lesson"}))),
            (
                "record",
                rule("Seen", &json!({"source":"observed","evidence":"seen"})),
            ),
            ("record", rule("Again", &json!({"confirms":"0123abcd"}))),
            ("import", json!({"name":"all.json"})),
            ("search", json!({"query":"tabs"})),
            // Another server's tools of the same names.
            ("record", json!({"title":"A song"})),
            ("update", json!({"issue":"ABC-1","title":"Done"})),
        ] {
            assert!(Write::of(tool, &input).is_none(), "{tool} {input}");
        }
        for tool in ASKING_TOOLS {
            let input = match tool {
                "record" => rule("Tabs", &json!({"type":" Preference "})),
                "import" => json!({"name":"all.json","apply":true}),
                _ => json!({"memory_id":"0123abcd"}),
            };
            assert!(Write::of(tool, &input).is_some(), "{tool}");
        }
    }

    #[test]
    fn the_short_words_say_what_the_calls_fields_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("m.sqlite3");
        let tabs = stored(
            &db,
            &rule("Always use tabs", &json!({"reason":"Alignment"})),
        );
        let fact = stored(&db, &rule("The office is in Oslo", &json!({"type":"fact"})));
        let here = json!({"scope":"project","project":"github.com/acme/app"});
        for (tool, input, brief) in [
            (
                "record",
                rule("Sign every commit", &here),
                Some("Save as your rule for github.com/acme/app?"),
            ),
            (
                "record",
                rule("Never use tabs", &json!({"supersedes":[tabs]})),
                Some("Save as your rule for every project?\nReplaces your rule: Always use tabs"),
            ),
            (
                "update",
                json!({"memory_id":tabs,"title":"Tabs","reason":"Width"}),
                Some(
                    "Change your rule for every project: Always use tabs?\nBefore: Reason: Alignment",
                ),
            ),
            (
                "update",
                json!({"memory_id":tabs,"scope":"project","project":"github.com/acme/app"}),
                Some(
                    "Change your rule for github.com/acme/app: Always use tabs?\nBefore, it was for: every project",
                ),
            ),
            // What the fields hide or leave out is shown in full.
            ("record", rule("Sign\u{200B}every commit", &json!({})), None),
            (
                "update",
                json!({"memory_id":fact,"type":"preference"}),
                None,
            ),
            ("forget", json!({"memory_id":tabs}), None),
        ] {
            let write = Write::of(tool, &input).unwrap();
            let question = write.question(&db, Zone::Hosted).unwrap().unwrap();
            assert_eq!(question.brief, brief.unwrap_or(&question.text), "{input}");
        }
    }
}
