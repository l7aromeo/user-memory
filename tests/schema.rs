//! Guards for schema changes: every schema version has a committed snapshot,
//! and a store built from any earlier snapshot migrates to exactly the
//! current schema without losing data.
//!
//! Bumping the schema: add `vN.sql` (this test writes it for you when it is
//! missing) and `vN.seed.sql` with rows of every kind for that version, list
//! the previous version in `earlier_snapshots!`, and never edit the snapshot
//! of an earlier version.

#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;
#[path = "support/older.rs"]
mod older;
use older::{back_to_v11, parse, snapshots};
#[path = "support/damage.rs"]
#[allow(dead_code, reason = "each test file uses part of the shared damage")]
mod damage;

use rusqlite::{Connection, types::ValueRef};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

fn user_memory(home: &Path, db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_user-memory"))
        .args(titled(args))
        .sandboxed(home)
        .env("USER_MEMORY_DB", db)
        .env_remove("USER_MEMORY_URL")
        .env_remove("USER_MEMORY_TOKEN_FILE")
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A store created by this binary, in its own directory.
fn fresh() -> (TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let db = dir.path().join("memories.sqlite3");
    let out = user_memory(dir.path(), &db, &["search"]);
    assert!(out.status.success(), "{}", stderr(&out));
    (dir, db)
}

/// The schema version this binary creates.
fn current_version() -> i64 {
    let (_dir, db) = fresh();
    version(&db)
}

fn version(db: &Path) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

/// The schema's statements in creation order, leaving out what SQLite
/// derives itself: automatic indexes and the shadow tables of virtual tables.
fn statements(db: &Path) -> Vec<String> {
    let conn = Connection::open(db).unwrap();
    let virtual_tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE sql LIKE 'CREATE VIRTUAL TABLE%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    conn.prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY rowid")
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .filter(|(kind, name, _)| {
            let shadow = kind == "table"
                && virtual_tables
                    .iter()
                    .any(|table| name.starts_with(&format!("{table}_")));
            !shadow && !name.starts_with("sqlite_")
        })
        .map(|(_, _, sql)| sql)
        .collect()
}

fn render(version: i64, statements: &[String]) -> String {
    let mut text = format!(
        "-- Schema version {version} of a fresh user-memory store: sqlite_master in\n-- creation order, without automatic indexes or FTS5 shadow tables.\n-- Written by tests/schema.rs; never edit the snapshot of a released version.\n"
    );
    for statement in statements {
        text.push_str(statement);
        text.push_str("\n;\n");
    }
    text
}

/// A statement with layout and identifier quoting removed outside string
/// literals: ALTER TABLE quotes renamed tables and reflows added columns.
fn normalize(sql: &str) -> String {
    let mut out = String::new();
    let mut literal = false;
    let mut space = false;
    for c in sql.chars() {
        if literal {
            out.push(c);
            literal = c != '\'';
            continue;
        }
        match c {
            '\'' => {
                if space && !out.is_empty() && !out.ends_with(['(', ',']) {
                    out.push(' ');
                }
                space = false;
                literal = true;
                out.push(c);
            }
            '"' => {}
            c if c.is_whitespace() => space = true,
            '(' | ')' | ',' | ';' => {
                space = false;
                out.push(c);
            }
            c => {
                if space && !out.is_empty() && !out.ends_with(['(', ',']) {
                    out.push(' ');
                }
                space = false;
                out.push(c);
            }
        }
    }
    out
}

fn normalized(statements: &[String]) -> Vec<String> {
    let mut found: Vec<String> = statements.iter().map(|s| normalize(s)).collect();
    found.sort();
    found
}

fn snapshot_versions() -> Vec<i64> {
    let mut found: Vec<i64> = fs::read_dir(snapshots())
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().unwrap();
            name.strip_prefix('v')?.strip_suffix(".sql")?.parse().ok()
        })
        .collect();
    found.sort();
    found
}

/// A store at schema version `n`, built from its snapshot and seed rows.
fn store_from_snapshot(dir: &Path, n: i64) -> PathBuf {
    let db = dir.join("memories.sqlite3");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(&fs::read_to_string(snapshots().join(format!("v{n}.sql"))).unwrap())
        .unwrap();
    conn.pragma_update(None, "user_version", n).unwrap();
    conn.execute_batch(&fs::read_to_string(snapshots().join(format!("v{n}.seed.sql"))).unwrap())
        .unwrap();
    db
}

/// Every row of `sql`, every column, as text.
fn rows(conn: &Connection, sql: &str) -> Vec<String> {
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    let mut rows = statement.query([]).unwrap();
    let mut found = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        found.push(
            (0..columns)
                .map(|i| match row.get_ref(i).unwrap() {
                    ValueRef::Null => "NULL".to_owned(),
                    ValueRef::Integer(n) => n.to_string(),
                    ValueRef::Real(x) => x.to_string(),
                    ValueRef::Text(t) => format!("'{}'", String::from_utf8_lossy(t)),
                    ValueRef::Blob(b) => format!("{b:02x?}"),
                })
                .collect::<Vec<_>>()
                .join(" | "),
        );
    }
    found
}

/// What a migration must keep of a store from schema version `version`,
/// in the columns and tables that version has, so a store and its
/// migration compare alike. A step that renames or reshapes one of these
/// columns updates the query here along with it.
fn data(db: &Path, version: i64) -> Vec<Vec<String>> {
    let conn = Connection::open(db).unwrap();
    let until = if version >= UNTIL_VERSION {
        ",until_kind,until_value,until_project"
    } else {
        ""
    };
    let mut queries = vec![
        format!(
            "SELECT id,created_at,updated_at,memory_type,category,context,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,last_confirmed_at{until} FROM memories ORDER BY id"
        ),
        "SELECT memory_id,origin,first_seen FROM memory_origins ORDER BY 1,2".to_owned(),
        "SELECT a,b FROM memory_distinct ORDER BY 1,2".to_owned(),
        "SELECT id,model,dimensions,source,hex(vector) FROM memory_vectors ORDER BY id".to_owned(),
    ];
    if version >= SEQ_VERSION {
        queries.push(
            "SELECT memory,project,origin,at,read,recorded,shown,held,overridden,passage,seq FROM memory_use ORDER BY 1,2,3".to_owned(),
        );
        queries.push("SELECT id,seq FROM use_clock".to_owned());
        queries.push("SELECT memory,seq,passages FROM hold_reset ORDER BY 1".to_owned());
    } else if version >= USE_VERSION {
        queries.push(
            "SELECT memory,project,origin,at,read,recorded,shown,held,overridden,passage FROM memory_use ORDER BY 1,2,3".to_owned(),
        );
    }
    if version >= UNTIL_VERSION {
        queries.push(
            "SELECT memory_id,ended_at,how,evidence,origin FROM memory_ended ORDER BY 1".to_owned(),
        );
    }
    if version >= PAIRS_VERSION {
        queries.extend(
            [
                "SELECT a,b,model,dimensions FROM memory_pairs ORDER BY 1,2,3,4",
                "SELECT model,dimensions,length,floor FROM memory_pairs_state ORDER BY 1,2,3",
                "SELECT seq,id,model,dimensions,compared FROM memory_pairs_saved ORDER BY 1",
            ]
            .map(str::to_owned),
        );
    }
    queries.iter().map(|sql| rows(&conn, sql)).collect()
}

/// The first schema version that records which memories sessions used.
const USE_VERSION: i64 = 12;
/// The schema version this binary writes, which a migration reaches.
const LATEST: i64 = 19;
/// The first schema version that orders the writes of use.
const SEQ_VERSION: i64 = 14;

/// How many use rows the store at `db` holds.
fn use_rows(db: &Path) -> i64 {
    Connection::open(db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_use", [], |r| r.get(0))
        .unwrap()
}

/// The first schema version that keeps each memory's history.
const HISTORY_VERSION: i64 = 7;
/// The first schema version that counts the store's changes.
const CHANGES_VERSION: i64 = 10;
/// The first schema version that lets a memory hold until a condition.
const UNTIL_VERSION: i64 = 13;
/// The first schema version that keeps vector pairs between reviews.
const PAIRS_VERSION: i64 = 15;

/// The store's latest change and how many memories have a counted change.
fn changes(db: &Path) -> (i64, i64) {
    Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT last_change, (SELECT COUNT(*) FROM memory_changes) FROM store_changes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

/// Every event of the history of the store at `db`, or none for a store
/// from before history existed.
fn history(db: &Path) -> Option<Vec<String>> {
    let conn = Connection::open(db).unwrap();
    let kept: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name='memory_events')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    kept.then(|| {
        rows(
            &conn,
            "SELECT seq,memory_id,at,last_at,count,op,origin,client,before,imported FROM memory_events ORDER BY seq",
        )
    })
}

/// The keyword index of the store at `db`: every key with its memory's
/// columns, and every stored stem with its memory and column. FTS5's own
/// check runs first.
fn keyword_index(db: &Path) -> Vec<Vec<String>> {
    let conn = Connection::open(db).unwrap();
    conn.execute(
        "INSERT INTO search_words(search_words) VALUES('integrity-check')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE temp.stems USING fts5vocab(main,'search_words','instance')",
    )
    .unwrap();
    [
        "SELECT * FROM search_keys ORDER BY key",
        "SELECT k.id,s.doc % 256,s.col,s.term FROM temp.stems s JOIN search_keys k ON k.key=s.doc / 256 ORDER BY 1,2,3,4",
        "SELECT k.id,w.rowid % 256,w.start,w.length FROM search_words w JOIN search_keys k ON k.key=w.rowid / 256 ORDER BY 1,2",
        "SELECT COUNT(*),stemmed_by FROM search_pending,search_state",
    ]
    .iter()
    .map(|sql| rows(&conn, sql))
    .collect()
}

/// [`keyword_index`] of a copy of the store at `db` after `reindex` built
/// its index afresh.
fn rebuilt_keyword_index(dir: &Path, db: &Path) -> Vec<Vec<String>> {
    let copy = dir.join("rebuilt.sqlite3");
    Connection::open(db)
        .unwrap()
        .backup(
            rusqlite::MAIN_DB,
            &copy,
            None::<fn(rusqlite::backup::Progress)>,
        )
        .unwrap();
    let out = user_memory(dir, &copy, &["reindex"]);
    assert!(out.status.success(), "{}", stderr(&out));
    keyword_index(&copy)
}

/// The first schema version whose memories carry titles.
const TITLED_VERSION: i64 = 3;

/// A titles map beside `db` giving each of its memories a title, for
/// migrations of stores from before titles existed.
fn titles_file(db: &Path) -> PathBuf {
    let conn = Connection::open(db).unwrap();
    let map: serde_json::Map<String, serde_json::Value> = conn
        .prepare("SELECT id, rowid FROM memories NOT INDEXED")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .unwrap()
        .map(|row| {
            let (id, rowid) = row.unwrap();
            (id, format!("Memory {rowid}").into())
        })
        .collect();
    let path = db.with_file_name("titles.json");
    fs::write(&path, serde_json::Value::from(map).to_string()).unwrap();
    path
}

/// `migrate` for a store at version `n`, with a titles map when it needs one.
fn migrate(dir: &Path, db: &Path, n: i64) -> Output {
    let map = titles_file(db);
    let mut args = vec!["migrate", "--db", db.to_str().unwrap()];
    if n < TITLED_VERSION {
        args.extend(["--titles", map.to_str().unwrap()]);
    }
    user_memory(dir, db, &args)
}

fn backups(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bak"))
        .collect()
}

// Changing the schema without a snapshot for its version fails here.
#[test]
fn the_current_schema_matches_its_committed_snapshot() {
    let (_dir, db) = fresh();
    let current = version(&db);
    let expected = render(current, &statements(&db));
    let path = snapshots().join(format!("v{current}.sql"));
    let committed = fs::read_to_string(&path).unwrap_or_default();
    if committed != expected {
        let written = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("v{current}.sql"));
        fs::write(&written, &expected).unwrap();
        panic!(
            "{} does not match schema version {current}. If the version is new, copy {} there and add v{current}.seed.sql; if not, bump SCHEMA_VERSION and add a migration step.",
            path.display(),
            written.display()
        );
    }
    assert_eq!(parse(&committed), statements(&db));
    assert!(
        snapshots().join(format!("v{current}.seed.sql")).is_file(),
        "every snapshot needs seed rows"
    );
}

/// One module per schema snapshot below the current version, holding the
/// tests that start from that snapshot. Each version is its own case, so
/// nextest runs them in parallel and a new version adds a case rather than
/// lengthening one test toward the time limit.
/// `every_earlier_snapshot_has_its_cases` checks that the list is complete.
macro_rules! earlier_snapshots {
    ($($version:ident),* $(,)?) => {
        const EARLIER_SNAPSHOTS: &[&str] = &[$(stringify!($version)),*];
        $(
            mod $version {
                fn from() -> i64 {
                    super::snapshot_number(stringify!($version))
                }

                #[test]
                fn migrates_to_the_current_schema_and_keeps_its_data() {
                    super::a_snapshot_migrates_to_the_current_schema_and_keeps_its_data(from());
                }

                #[test]
                fn is_refused_until_migrated() {
                    super::a_store_from_an_earlier_version_is_refused_until_migrated(from());
                }

                #[test]
                fn a_damaged_store_migrates_only_after_repair_and_keeps_every_memory() {
                    super::a_damaged_store_migrates_only_after_repair(from());
                }
            }
        )*
    };
}

earlier_snapshots!(
    v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15, v16, v17, v18,
);

/// The version a case module of `earlier_snapshots!` is named after.
fn snapshot_number(module: &str) -> i64 {
    module.strip_prefix('v').unwrap().parse().unwrap()
}

// A schema bump makes the previous version an earlier snapshot; until it is
// listed, nothing tests migrating from it.
#[test]
fn every_earlier_snapshot_has_its_cases() {
    let current = current_version();
    let earlier: Vec<i64> = snapshot_versions()
        .into_iter()
        .filter(|&n| n < current)
        .collect();
    let listed: Vec<i64> = EARLIER_SNAPSHOTS
        .iter()
        .map(|module| snapshot_number(module))
        .collect();
    assert_eq!(
        listed, earlier,
        "list every snapshot below version {current} in earlier_snapshots! in tests/schema.rs"
    );
}

// A damaged store is refused until it is repaired: migrating copies its
// rows, and copying them through a damaged index could lose some.
fn a_damaged_store_migrates_only_after_repair(from: i64) {
    let current = current_version();
    for (name, damage) in damage::ALL {
        let dir = tempdir().unwrap();
        let db = store_from_snapshot(dir.path(), from);
        let memories = damage::rows(&db);
        damage(&db);
        let damaged = fs::read(&db).unwrap();
        let refused = migrate(dir.path(), &db, from);
        assert!(!refused.status.success(), "v{from} {name}");
        assert!(
            stderr(&refused).contains("run `user-memory repair` first"),
            "v{from} {name}: {}",
            stderr(&refused)
        );
        assert_eq!(fs::read(&db).unwrap(), damaged, "v{from} {name}");
        assert!(backups(dir.path()).is_empty(), "v{from} {name}");
        let repaired = user_memory(dir.path(), &db, &["repair", "--db", db.to_str().unwrap()]);
        assert!(
            repaired.status.success(),
            "v{from} {name}: {}",
            stderr(&repaired)
        );
        let migrated = migrate(dir.path(), &db, from);
        assert!(
            migrated.status.success(),
            "v{from} {name}: {}",
            stderr(&migrated)
        );
        assert_eq!(version(&db), current, "v{from} {name}");
        assert_eq!(damage::rows(&db), memories, "v{from} {name}: memories lost");
        assert_eq!(
            damage::check(&db, "integrity_check"),
            ["ok"],
            "v{from} {name}"
        );
    }
}

// Version 14 gives the use rows a seq in time order and sets each
// memory's resets where its rows' times put them: a row in the same
// second as the change still counts as after it, as it did, and one a
// second before does not (#240).
/// Every trigger of the store at `db`, by name, with its SQL.
fn triggers(db: &Path) -> std::collections::BTreeMap<String, String> {
    let conn = Connection::open(db).unwrap();
    let mut statement = conn
        .prepare("SELECT name,sql FROM sqlite_master WHERE type='trigger'")
        .unwrap();
    statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The triggers version 19 writes again, since they list a memory's
/// columns and it adds one.
const LIST_COLUMNS: [&str; 3] = [
    "memory_change_updated",
    "memory_event_changed",
    "memory_use_reset",
];

// Version 19 adds the guard's column: no memory gets a guard, no event is
// written, and only the triggers that list the columns change.
#[test]
fn migrating_to_version_19_gives_no_memory_a_guard_and_keeps_the_history() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 18);
    let (events, before) = (history(&db).unwrap(), triggers(&db));
    let out = migrate(dir.path(), &db, 18);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(history(&db).unwrap(), events, "every event kept as it was");
    let after = triggers(&db);
    assert_eq!(after.len(), before.len());
    let changed: Vec<&String> = before
        .iter()
        .filter(|(name, sql)| after.get(*name) != Some(sql))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(changed, LIST_COLUMNS);
    let guards: i64 = Connection::open(&db)
        .unwrap()
        .query_row("SELECT count(guard) FROM memories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(guards, 0);
}

// Version 18 rebuilds the history's table for its new operation: a
// version 17 store holding an event of every operation keeps each row as
// it was, and every trigger with the same SQL but for those of version 19,
// gaining only the two that keep a decline; the rebuilt table takes the
// new operation.
#[test]
fn migrating_to_version_18_keeps_every_event_and_trigger() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 17);
    let conn = Connection::open(&db).unwrap();
    let snapshot = fs::read_to_string(snapshots().join("v17.sql")).unwrap();
    let list = snapshot.split("op IN (").nth(1).unwrap();
    let ops: Vec<&str> = list[..list.find(')').unwrap()]
        .split(',')
        .map(|op| op.trim_matches('\''))
        .collect();
    assert_eq!(ops.len(), 14, "{ops:?}");
    for (n, op) in ops.iter().enumerate() {
        conn.execute(
            "INSERT INTO memory_events (memory_id,at,last_at,count,op,origin,client,before,imported) VALUES ('1a2b3c4d-1111-4aaa-8aaa-000000000001',?2,?2,?3,?1,'chat/every','cli',json_object('n',?3),CASE WHEN ?1='import' THEN 'file.json@2026-10-01T00:00:00Z' END)",
            rusqlite::params![op, format!("2026-10-{:02} 10:00:00", n + 1), i64::try_from(n + 1).unwrap()],
        )
        .unwrap();
    }
    drop(conn);
    let events = history(&db).unwrap();
    let before = triggers(&db);
    let out = migrate(dir.path(), &db, 17);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(history(&db).unwrap(), events, "every event kept as it was");
    let after = triggers(&db);
    for (name, sql) in &before {
        if !LIST_COLUMNS.contains(&name.as_str()) {
            assert_eq!(after.get(name), Some(sql), "{name} kept with its SQL");
        }
    }
    let added: Vec<&String> = after
        .keys()
        .filter(|name| !before.contains_key(*name))
        .collect();
    assert_eq!(
        added,
        ["memory_event_no_targets", "memory_no_targets_cleared"]
    );
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "INSERT INTO memory_no_targets(memory) VALUES ('1a2b3c4d-1111-4aaa-8aaa-000000000001')",
        [],
    )
    .unwrap();
    let op: String = conn
        .query_row(
            "SELECT op FROM memory_events ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(op, "no_targets");
}

#[test]
fn migrating_to_version_14_orders_use_by_time_and_keeps_every_count() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 13);
    let conn = Connection::open(&db).unwrap();
    // 1111 changed and was confirmed at 2026-10-02 09:00:00, 3333 changed
    // at 2026-10-03 11:00:00.
    conn.execute_batch(
        "INSERT INTO memory_use (memory,project,origin,at,read,recorded,shown,held,overridden,passage) VALUES
('1a2b3c4d-1111-4aaa-8aaa-000000000001','github.com/x/y','chat/before','2026-10-02 08:59:59',0,0,0,1,1,NULL),
('1a2b3c4d-1111-4aaa-8aaa-000000000001','github.com/x/y','chat/same','2026-10-02 09:00:00',0,0,0,1,1,NULL),
('1a2b3c4d-3333-4aaa-8aaa-000000000003','github.com/x/y','chat/p-before','2026-10-03 10:59:59',0,0,1,NULL,NULL,1),
('1a2b3c4d-3333-4aaa-8aaa-000000000003','github.com/x/y','chat/p-same','2026-10-03 11:00:00',0,0,1,NULL,NULL,1);",
    )
    .unwrap();
    drop(conn);
    let out = migrate(dir.path(), &db, 13);
    assert!(out.status.success(), "{}", stderr(&out));
    let conn = Connection::open(&db).unwrap();
    let by_seq = rows(&conn, "SELECT memory,origin FROM memory_use ORDER BY seq");
    let by_time = rows(
        &conn,
        "SELECT memory,origin FROM memory_use ORDER BY julianday(at),memory,origin",
    );
    assert_eq!(by_seq, by_time);
    let seq = |origin: &str| -> i64 {
        conn.query_row(
            "SELECT seq FROM memory_use WHERE origin=?1",
            [origin],
            |r| r.get(0),
        )
        .unwrap()
    };
    let reset = |memory: &str, column: &str| -> Option<i64> {
        conn.query_row(
            &format!("SELECT {column} FROM hold_reset WHERE memory=?1"),
            [memory],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        reset("1a2b3c4d-1111-4aaa-8aaa-000000000001", "seq"),
        Some(seq("chat/before"))
    );
    assert!(seq("chat/same") > seq("chat/before"));
    assert_eq!(
        reset("1a2b3c4d-3333-4aaa-8aaa-000000000003", "passages"),
        Some(seq("chat/p-before"))
    );
    assert!(seq("chat/p-same") > seq("chat/p-before"));
    let clock: i64 = conn
        .query_row("SELECT seq FROM use_clock", [], |r| r.get(0))
        .unwrap();
    let largest: i64 = conn
        .query_row("SELECT max(seq) FROM memory_use", [], |r| r.get(0))
        .unwrap();
    assert_eq!(clock, largest);
}

// The current snapshot migrates as up to date, with no backup, and keeps
// its data as the earlier ones do.
#[test]
fn the_current_snapshot_is_up_to_date_and_keeps_its_data() {
    let current = current_version();
    assert_eq!(snapshot_versions().last(), Some(&current));
    a_snapshot_migrates_to_the_current_schema_and_keeps_its_data(current);
}

// Bumping the version without a migration, or with a lossy one, fails here.
fn a_snapshot_migrates_to_the_current_schema_and_keeps_its_data(n: i64) {
    let (_fresh_dir, fresh_db) = fresh();
    let current = version(&fresh_db);
    let target = normalized(&statements(&fresh_db));
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), n);
    let before = data(&db, n);
    assert!(
        before.iter().all(|rows| !rows.is_empty()),
        "v{n}.seed.sql must seed every table: {before:?}"
    );
    let events = history(&db);
    assert_eq!(
        events.as_ref().is_some_and(|events| !events.is_empty()),
        n >= HISTORY_VERSION,
        "v{n}.seed.sql must seed the history once it exists"
    );
    let out = migrate(dir.path(), &db, n);
    assert!(out.status.success(), "v{n}: {}", stderr(&out));
    if n == current {
        assert!(stdout(&out).contains("is up to date"), "{}", stdout(&out));
        assert!(backups(dir.path()).is_empty());
    } else {
        assert!(
            stdout(&out).contains(&format!("from schema version {n} to {current}")),
            "{}",
            stdout(&out)
        );
        assert_eq!(backups(dir.path()).len(), 1);
    }
    assert_eq!(version(&db), current);
    assert_eq!(normalized(&statements(&db)), target, "v{n}");
    assert_eq!(data(&db, n), before, "v{n} lost data");
    // A store from before use was recorded gains none.
    if n < USE_VERSION {
        assert_eq!(use_rows(&db), 0, "v{n} gained use");
    }
    // A store from before conditions gets none, and no memory ends.
    if n < UNTIL_VERSION {
        let conn = Connection::open(&db).unwrap();
        let held: (i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM memories WHERE until_kind!='' OR until_value!='' OR until_project!=''),(SELECT COUNT(*) FROM memory_ended)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(held, (0, 0), "v{n} wrote a condition or an end");
    }
    // A store from before kept pairs gets none and nothing due: its
    // first review compares every pair.
    if n < PAIRS_VERSION {
        let kept: i64 = Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT (SELECT COUNT(*) FROM memory_pairs)+(SELECT COUNT(*) FROM memory_pairs_state)+(SELECT COUNT(*) FROM memory_pairs_saved)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 0, "v{n} gained kept pairs");
    }
    // The migration writes no memory: a store reaching the counter's
    // version has counted no change yet.
    if n < CHANGES_VERSION {
        assert_eq!(changes(&db), (0, 0), "v{n} counted a change");
    }
    // A store from before history starts with none; one with history
    // keeps every event as it was.
    assert_eq!(
        history(&db),
        Some(events.unwrap_or_default()),
        "v{n} history"
    );
    let index = keyword_index(&db);
    assert!(
        !index[1].is_empty() && !index[2].is_empty(),
        "v{n}: the index holds rows"
    );
    assert_eq!(index, rebuilt_keyword_index(dir.path(), &db), "v{n}");
    let recalled = user_memory(
        dir.path(),
        &db,
        &[
            "search",
            "--status",
            "all",
            "--page-size",
            "20",
            "--project",
            "github.com/x/y",
        ],
    );
    assert!(recalled.status.success(), "v{n}: {}", stderr(&recalled));
    let recalled: serde_json::Value = serde_json::from_slice(&recalled.stdout).unwrap();
    assert_eq!(
        recalled["memories"].as_array().unwrap().len(),
        before[0].len(),
        "v{n}"
    );
}

#[test]
fn normalizing_ignores_layout_and_quoting_but_not_literals() {
    assert_eq!(
        normalize("CREATE TABLE \"t\" (x TEXT,\n    y TEXT DEFAULT 'a  b')"),
        normalize("CREATE TABLE t(x TEXT, y TEXT DEFAULT 'a  b')")
    );
    assert_ne!(
        normalize("CREATE TABLE t(y TEXT DEFAULT 'a  b')"),
        normalize("CREATE TABLE t(y TEXT DEFAULT 'a b')")
    );
    assert_ne!(
        normalize("CREATE TABLE t(x INT)"),
        normalize("CREATE TABLE t(x TEXT)")
    );
    assert_eq!(
        parse(
            "-- c\nCREATE TABLE a(x)\n;\nCREATE TRIGGER t AFTER DELETE ON a BEGIN\n    DELETE FROM a;\nEND\n;\n"
        ),
        [
            "CREATE TABLE a(x)",
            "CREATE TRIGGER t AFTER DELETE ON a BEGIN\n    DELETE FROM a;\nEND"
        ]
    );
}

// A store from a later version is refused everywhere and left as it is.
#[test]
fn a_store_from_a_newer_version_is_refused_and_left_unchanged() {
    let (dir, db) = fresh();
    let newer = version(&db) + 1;
    Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", newer)
        .unwrap();
    let before = fs::read(&db).unwrap();
    for args in [
        &["migrate"][..],
        &["search"],
        &["index"],
        &["record", "--category", "x", "--content", "y"],
        &["export", "-"],
    ] {
        let out = user_memory(dir.path(), &db, args);
        assert!(!out.status.success(), "{args:?}");
        assert!(
            stderr(&out).contains(&format!(
                "has schema version {newer}, but this user-memory is older than the store"
            )) && stderr(&out).contains("update user-memory and restart your client"),
            "{args:?}: {}",
            stderr(&out)
        );
    }
    let hook = user_memory(
        dir.path(),
        &db,
        &["session-start", dir.path().to_str().unwrap()],
    );
    assert!(
        stdout(&hook).contains("update user-memory and restart your client"),
        "{}",
        stdout(&hook)
    );
    let token = dir.path().join("token");
    fs::write(&token, "a".repeat(40)).unwrap();
    let host = user_memory(
        dir.path(),
        &db,
        &[
            "host",
            "--listen",
            "127.0.0.1:0",
            "--db",
            db.to_str().unwrap(),
            "--token-file",
            token.to_str().unwrap(),
        ],
    );
    assert!(!host.status.success());
    assert!(
        stderr(&host).contains("older than the store"),
        "{}",
        stderr(&host)
    );
    assert_eq!(fs::read(&db).unwrap(), before);
    assert!(backups(dir.path()).is_empty());
}

// Servers and the CLI never migrate: an earlier store points to setup.
fn a_store_from_an_earlier_version_is_refused_until_migrated(n: i64) {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), n);
    let before = fs::read(&db).unwrap();
    for args in [&["search"][..], &["index"]] {
        let out = user_memory(dir.path(), &db, args);
        assert!(!out.status.success(), "v{n} {args:?}");
        assert!(
            stderr(&out).contains(&format!(
                "has schema version {n}; run the installer again (or ./setup, or `user-memory migrate`) to upgrade it"
            )),
            "v{n} {args:?}: {}",
            stderr(&out)
        );
    }
    assert_eq!(fs::read(&db).unwrap(), before, "v{n}");
    let out = migrate(dir.path(), &db, n);
    assert!(out.status.success(), "v{n}: {}", stderr(&out));
    assert!(stdout(&out).contains("Backed up"), "{}", stdout(&out));
    assert!(user_memory(dir.path(), &db, &["search"]).status.success());
}

#[test]
fn migrate_needs_an_existing_local_store() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("missing.sqlite3");
    let out = user_memory(dir.path(), &db, &["migrate"]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("run setup to create one"),
        "{}",
        stderr(&out)
    );
    assert!(!db.exists());
    let remote = Command::new(env!("CARGO_BIN_EXE_user-memory"))
        .args(["migrate"])
        .sandboxed(dir.path())
        .env_remove("USER_MEMORY_DB")
        .env("USER_MEMORY_URL", "https://memory.example.invalid/mcp")
        .env("USER_MEMORY_TOKEN_FILE", dir.path().join("token"))
        .output()
        .unwrap();
    assert!(!remote.status.success());
    assert!(
        stderr(&remote).contains("Run migrate on the memory server"),
        "{}",
        stderr(&remote)
    );
}

/// `args` with `--title` set to the content and `--scope` to global when a
/// record gives none: most tests here are about other fields. A test about
/// the title or scope passes its own.
fn titled<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut args = args.to_vec();
    if args.first() == Some(&"record") && !args.contains(&"--scope") {
        args.extend(["--scope", "global"]);
    }
    if args.first() == Some(&"record") && !args.contains(&"--title") {
        let content = args
            .iter()
            .position(|a| *a == "--content")
            .and_then(|i| args.get(i + 1).copied());
        if let Some(content) = content {
            args.extend(["--title", content]);
        }
    }
    args
}

// Version 3 adds a title per memory, taken from a titles map the user
// approved. Without a complete, valid map the migration refuses and changes
// nothing, not even a backup; with one it stores each title as written once
// its whitespace is tidied, and changes nothing else, including recency and
// insertion order.
#[test]
fn migrating_to_version_3_takes_every_title_from_the_map() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 2);
    let ids: Vec<String> = Connection::open(&db)
        .unwrap()
        .prepare("SELECT id FROM memories ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let titles: Vec<String> = [
        "Prefer Rust — memory safety first",
        "Tabs, once",
        "Indent with four spaces in github.com/x/y",
        "Keep answers short 👍",
        "Direct, concise work",
    ]
    .iter()
    .map(|t| (*t).to_owned())
    .chain([format!("Consistent {}", "f".repeat(109))])
    .collect();
    assert_eq!(titles[5].chars().count(), 120);
    let full: serde_json::Map<String, serde_json::Value> = ids
        .iter()
        .zip(&titles)
        .map(|(id, title)| (id.clone(), title.as_str().into()))
        .collect();
    // A title's whitespace is tidied, never refused.
    let mut full = full;
    full.insert(ids[1].clone(), "  Tabs,\n  once ".into());
    let map_file = dir.path().join("titles.json");
    let migrate = |map: Option<serde_json::Value>| {
        let mut args = vec!["migrate"];
        if let Some(map) = map {
            fs::write(&map_file, map.to_string()).unwrap();
            args.extend(["--titles", map_file.to_str().unwrap()]);
        }
        user_memory(dir.path(), &db, &args)
    };
    let before = fs::read(&db).unwrap();
    let with = |id: &str, title: serde_json::Value| {
        let mut map = full.clone();
        map.insert(id.into(), title);
        Some(map.into())
    };
    let mut partial = full.clone();
    partial.remove(&ids[2]);
    for (case, map, expected) in [
        (
            "no map",
            None,
            format!("Untitled memories (6):\n  {}  Prefer Rust\n", ids[0]),
        ),
        (
            "partial",
            Some(partial.into()),
            format!(
                "Untitled memories (1):\n  {}  Indent with four spaces",
                ids[2]
            ),
        ),
        (
            "unknown id",
            with("1a2b3c4d-9999-4aaa-8aaa-000000000009", "Stray".into()),
            "not memories here (1):\n  1a2b3c4d-9999-4aaa-8aaa-000000000009".into(),
        ),
        (
            "empty",
            with(&ids[1], "".into()),
            format!("  {}: the title is empty", ids[1]),
        ),
        (
            "over 120",
            with(&ids[1], "x".repeat(121).into()),
            format!(
                "  {}: the title has 121 characters; the limit is 120",
                ids[1]
            ),
        ),
    ] {
        let out = migrate(map);
        assert!(!out.status.success(), "{case}");
        let error = stderr(&out);
        assert!(
            error.contains("Migrating to schema version 3 needs a title for every memory"),
            "{case}: {error}"
        );
        assert!(error.contains(&expected), "{case}: {error}");
        assert_eq!(fs::read(&db).unwrap(), before, "{case}");
        assert!(backups(dir.path()).is_empty(), "{case}");
    }

    let kept = "SELECT rowid,id,status,source,updated_at,content FROM memories ORDER BY rowid";
    let rows_before = rows(&Connection::open(&db).unwrap(), kept);
    let out = migrate(Some(full.clone().into()));
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        !stdout(&out).contains("No titles map was needed"),
        "{}",
        stdout(&out)
    );
    let conn = Connection::open(&db).unwrap();
    assert_eq!(rows(&conn, kept), rows_before);
    let stored: Vec<String> = conn
        .prepare("SELECT title FROM memories ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored, titles);
    // Search finds memories by their title words too.
    let found = user_memory(
        dir.path(),
        &db,
        &["search", "once", "--status", "all", "--scope", "all"],
    );
    assert!(found.status.success(), "{}", stderr(&found));
    let found: serde_json::Value = serde_json::from_slice(&found.stdout).unwrap();
    let found: Vec<&str> = found["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(found, [ids[1].as_str()]);
    // A map given for a store that needs none is reported, never ignored.
    let again = migrate(Some(full.into()));
    assert!(again.status.success(), "{}", stderr(&again));
    let current = current_version();
    assert!(
        stdout(&again).contains(&format!(
            "No titles map was needed: the store is already at schema version {current}."
        )),
        "{}",
        stdout(&again)
    );
}

// A check refuses as the migration would and changes nothing either way, so
// an upgrade can learn what it needs before it stops a running server.
#[test]
fn a_migration_check_changes_nothing() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 2);
    let map = titles_file(&db);
    let before = fs::read(&db).unwrap();
    let refused = user_memory(dir.path(), &db, &["migrate", "--check"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("needs a title for every memory"),
        "{}",
        stderr(&refused)
    );
    let ready = user_memory(
        dir.path(),
        &db,
        &["migrate", "--check", "--titles", map.to_str().unwrap()],
    );
    assert!(ready.status.success(), "{}", stderr(&ready));
    let current = current_version();
    assert!(
        stdout(&ready).contains(&format!(
            "can be migrated from schema version 2 to {current}; the check changed nothing."
        )),
        "{}",
        stdout(&ready)
    );
    assert_eq!(fs::read(&db).unwrap(), before);
    assert!(backups(dir.path()).is_empty());
}

// The map can come on stdin, as the Docker upgrade passes it.
#[test]
fn a_titles_map_can_come_from_stdin() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 2);
    let map = fs::read_to_string(titles_file(&db)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_user-memory"))
        .args(["migrate", "--titles", "-"])
        .sandboxed(dir.path())
        .env("USER_MEMORY_DB", &db)
        .env_remove("USER_MEMORY_URL")
        .env_remove("USER_MEMORY_TOKEN_FILE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(map.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(version(&db), current_version());
}

/// Every row of every table of the store at `db` but `store_changes`, whose
/// store id every migration renews, by table name.
fn every_row(db: &Path) -> Vec<(String, Vec<String>)> {
    let conn = Connection::open(db).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name!='store_changes' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    tables
        .into_iter()
        .map(|table| {
            let sql = if table == "search_words" {
                "SELECT rowid,* FROM search_words ORDER BY rowid".to_owned()
            } else {
                format!("SELECT * FROM {table} ORDER BY 1")
            };
            let found = rows(&conn, &sql);
            (table, found)
        })
        .collect()
}

/// The SQL of trigger `name` in the store at `db`.
fn trigger(db: &Path, name: &str) -> String {
    Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='trigger' AND name=?1",
            [name],
            |r| r.get(0),
        )
        .unwrap()
}

/// Turns the store at `db` back into a version 10 store: back to version 11
/// first, and version 11 only replaced `search_changed`, so its version 10
/// text and number are all that differ then.
fn back_to_v10(db: &Path) {
    back_to_v11(db);
    let snapshot = fs::read_to_string(snapshots().join("v10.sql")).unwrap();
    let old = parse(&snapshot)
        .into_iter()
        .find(|statement| statement.contains("TRIGGER search_changed"))
        .unwrap();
    let conn = Connection::open(db).unwrap();
    conn.execute_batch(&format!("DROP TRIGGER search_changed; {old};"))
        .unwrap();
    conn.pragma_update(None, "user_version", 10).unwrap();
}

// Version 11 replaces one trigger and writes nothing: every memory, every
// row of the keyword index and its queue, and every other table but the
// store id, as before, with memories queued and with none. The store is
// made by this binary and turned back to version 10, as the two versions'
// tables are the same: a real version 10 store made with this stemming
// differs only in its rows, and one made with another stemming has its
// index rebuilt, as v10::migrates_to_the_current_schema_and_keeps_its_data
// shows from the version 10 snapshot.
#[test]
fn migrating_to_version_11_writes_no_row() {
    for queued in [false, true] {
        let (dir, db) = fresh();
        for title in ["Indent with tabs", "Wrap at 100", "Sign every commit"] {
            let out = user_memory(
                dir.path(),
                &db,
                &[
                    "record",
                    "--scope",
                    "global",
                    "--type",
                    "preference",
                    "--category",
                    "style",
                    "--title",
                    title,
                    "--content",
                    title,
                    "--origin",
                    "chat/1",
                ],
            );
            assert!(out.status.success(), "{}", stderr(&out));
        }
        let new_trigger = trigger(&db, "search_changed");
        back_to_v10(&db);
        if queued {
            // Another program's update leaves its memory queued.
            Connection::open(&db)
                .unwrap()
                .execute(
                    "UPDATE memories SET title=title||'.' WHERE title='Wrap at 100'",
                    [],
                )
                .unwrap();
        }
        let before = every_row(&db);
        let pending = &before
            .iter()
            .find(|(t, _)| t == "search_pending")
            .unwrap()
            .1;
        assert_eq!(pending.len(), usize::from(queued), "queued {queued}");
        let out = migrate(dir.path(), &db, 10);
        assert!(out.status.success(), "{}", stderr(&out));
        assert!(
            stdout(&out).contains(&format!("from schema version 10 to {LATEST}")),
            "{}",
            stdout(&out)
        );
        assert_eq!(backups(dir.path()).len(), 1, "the backup is taken first");
        assert_eq!(version(&db), LATEST);
        assert_eq!(trigger(&db, "search_changed"), new_trigger);
        // Later steps add columns and tables of their own; in version 11's
        // shape, every row is as it was, and no use was recorded.
        back_to_v11(&db);
        let mut after = every_row(&db);
        after.retain(|(table, _)| table != "memory_use");
        assert_eq!(after, before, "queued {queued}");
    }
}

// Versions 12 and 13 write no row: every table as before, the store id
// included, no use and no end. The store is made by this binary and
// turned back to version 11, then compared in that shape again.
#[test]
fn migrating_from_version_11_writes_no_row() {
    let (dir, db) = fresh();
    for title in ["Indent with tabs", "Wrap at 100"] {
        let out = user_memory(
            dir.path(),
            &db,
            &[
                "record",
                "--scope",
                "global",
                "--type",
                "preference",
                "--category",
                "style",
                "--title",
                title,
                "--content",
                title,
                "--origin",
                "chat/1",
            ],
        );
        assert!(out.status.success(), "{}", stderr(&out));
    }
    back_to_v11(&db);
    let before = every_row(&db);
    let out = migrate(dir.path(), &db, 11);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).contains(&format!("from schema version 11 to {LATEST}")),
        "{}",
        stdout(&out)
    );
    assert_eq!(backups(dir.path()).len(), 1, "the backup is taken first");
    assert_eq!(version(&db), LATEST);
    assert_eq!(use_rows(&db), 0);
    let ended: i64 = Connection::open(&db)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_ended", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ended, 0);
    back_to_v11(&db);
    assert_eq!(every_row(&db), before);
}

// A migration that fails after version 11's step has run, as one that
// finds rows referring to a missing memory does at its last check, rolls
// the step back with everything else: the store keeps version 10 and its
// trigger, and migrates once repaired.
#[test]
fn a_migration_rolled_back_after_version_11_runs_again() {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), 10);
    let old_trigger = trigger(&db, "search_changed");
    let conn = Connection::open(&db).unwrap();
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    conn.execute(
        "INSERT INTO memory_origins(memory_id,origin,first_seen) VALUES ('00000000-0000-4000-8000-000000000099','chat/9','2026-01-01 00:00:00')",
        [],
    )
    .unwrap();
    drop(conn);
    let before = every_row(&db);
    let out = migrate(dir.path(), &db, 10);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("Migration rolled back"),
        "{}",
        stderr(&out)
    );
    assert_eq!(version(&db), 10);
    assert_eq!(trigger(&db, "search_changed"), old_trigger);
    assert_eq!(every_row(&db), before);
    let first = backups(dir.path());
    assert_eq!(first.len(), 1);
    assert!(
        stderr(&out).contains(&format!("a backup is at {}", first[0].display())),
        "{}",
        stderr(&out)
    );
    Connection::open(&db)
        .unwrap()
        .execute(
            "DELETE FROM memory_origins WHERE memory_id NOT IN (SELECT id FROM memories)",
            [],
        )
        .unwrap();
    let repaired = every_row(&db);
    // Run again at once, most often within the same second: the second
    // backup takes a name of its own and the first stays as it was.
    let out = migrate(dir.path(), &db, 10);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(version(&db), LATEST);
    assert_ne!(trigger(&db, "search_changed"), old_trigger);
    let printed = stdout(&out);
    let second = PathBuf::from(
        printed
            .lines()
            .next()
            .and_then(|line| line.rsplit_once(" to "))
            .map(|(_, path)| path)
            .unwrap_or_else(|| panic!("no backup named: {printed}")),
    );
    let mut both = backups(dir.path());
    both.sort();
    let mut expected = vec![first[0].clone(), second.clone()];
    expected.sort();
    assert_eq!(both, expected);
    assert_eq!(every_row(&first[0]), before);
    assert_eq!(every_row(&second), repaired);
}

// A store migrated from before kept pairs keeps none, and its first review
// compares every pair and keeps what it found, down to the cutoffs' floor;
// the next review answers the same from them.
#[test]
fn the_first_review_after_the_upgrade_keeps_its_pairs() {
    first_review_after_upgrading_from(PAIRS_VERSION - 1);
}

// The same across two versions, as a store that skipped a release migrates.
#[test]
fn the_first_review_after_an_upgrade_across_two_versions_keeps_its_pairs() {
    first_review_after_upgrading_from(PAIRS_VERSION - 2);
}

/// Migrates the snapshot of version `from`, then reviews it twice.
fn first_review_after_upgrading_from(from: i64) {
    let dir = tempdir().unwrap();
    let db = store_from_snapshot(dir.path(), from);
    let out = migrate(dir.path(), &db, from);
    assert!(out.status.success(), "{}", stderr(&out));
    let conn = Connection::open(&db).unwrap();
    // A second vector of the seed's model, the same as the first.
    conn.execute(
        "INSERT INTO memory_vectors (id,model,dimensions,source,vector) VALUES ('1a2b3c4d-3333-4aaa-8aaa-000000000003','test-model',3,'Indent with four spaces',X'0000803F0000000000000000')",
        [],
    )
    .unwrap();
    let kept = |conn: &Connection| -> (Vec<String>, Vec<String>, Vec<String>) {
        (
            rows(
                conn,
                "SELECT a,b,model,dimensions FROM memory_pairs ORDER BY 1,2",
            ),
            rows(
                conn,
                "SELECT model,dimensions,length FROM memory_pairs_state ORDER BY 1",
            ),
            rows(
                conn,
                "SELECT id FROM memory_pairs_saved WHERE compared=0 ORDER BY 1",
            ),
        )
    };
    let (pairs, state, due) = kept(&conn);
    assert!(pairs.is_empty() && state.is_empty(), "{pairs:?} {state:?}");
    assert_eq!(due.len(), 1, "the new vector is due");
    let review = || {
        let out = Command::new(env!("CARGO_BIN_EXE_user-memory"))
            .args(["review"])
            .sandboxed(dir.path())
            .env("USER_MEMORY_DB", &db)
            .env_remove("USER_MEMORY_URL")
            .env_remove("USER_MEMORY_TOKEN_FILE")
            .env("USER_MEMORY_EMBED_URL", "http://127.0.0.1:9/v1/embeddings")
            .env("USER_MEMORY_EMBED_ALLOW_HTTP", "1")
            .env("USER_MEMORY_EMBED_MODEL", "test-model")
            .env("USER_MEMORY_EMBED_DIMENSIONS", "3")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out)
    };
    let first = review();
    let (pairs, state, due) = kept(&conn);
    assert_eq!(
        pairs.len(),
        1,
        "the two alike vectors are kept as a pair: {pairs:?}"
    );
    assert_eq!(state.len(), 1, "{state:?}");
    assert!(due.is_empty(), "{due:?}");
    assert_eq!(review(), first);
}

/// What another program's write could change in the store at `db`: every
/// row of every table, the store id with it, and which row each memory is.
fn whole_store(db: &Path) -> Vec<(String, Vec<String>)> {
    let conn = Connection::open(db).unwrap();
    let mut found = every_row(db);
    found.push((
        "store_changes".to_owned(),
        rows(&conn, "SELECT * FROM store_changes"),
    ));
    found.push((
        "memories by rowid".to_owned(),
        rows(&conn, "SELECT rowid,id FROM memories ORDER BY rowid"),
    ));
    found
}

/// A store this binary made, holding two preferences from different
/// conversations and a pattern inferred from both, with their ids.
struct Layout {
    dir: TempDir,
    db: PathBuf,
    tabs: String,
    wrap: String,
    pattern: String,
}

impl Layout {
    fn new() -> Self {
        let (dir, db) = fresh();
        let mut layout = Layout {
            dir,
            db,
            tabs: String::new(),
            wrap: String::new(),
            pattern: String::new(),
        };
        layout.tabs = layout.record(&["--content", "Indent with tabs", "--origin", "chat/1"]);
        layout.wrap = layout.record(&["--content", "Wrap at 100", "--origin", "chat/2"]);
        let (tabs, wrap) = (layout.tabs.clone(), layout.wrap.clone());
        layout.pattern = layout.id(&[
            "record",
            "--type",
            "pattern",
            "--source",
            "inferred",
            "--category",
            "style",
            "--content",
            "Cares about layout",
            "--evidence-id",
            &tabs,
            "--evidence-id",
            &wrap,
        ]);
        layout
    }

    /// Runs user-memory and returns the id its reply names.
    fn id(&self, args: &[&str]) -> String {
        let reply: serde_json::Value = serde_json::from_str(&self.ok(args)).unwrap();
        reply["id"].as_str().unwrap().to_owned()
    }

    /// Records a style preference with `args` and returns its id.
    fn record(&self, args: &[&str]) -> String {
        self.id(&[
            &["record", "--type", "preference", "--category", "style"][..],
            args,
        ]
        .concat())
    }

    /// Runs user-memory, which must succeed, and returns what it printed.
    fn ok(&self, args: &[&str]) -> String {
        let out = user_memory(self.dir.path(), &self.db, args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    }

    fn rowid(&self, id: &str) -> i64 {
        Connection::open(&self.db)
            .unwrap()
            .query_row("SELECT rowid FROM memories WHERE id=?1", [id], |r| r.get(0))
            .unwrap()
    }

    fn column(&self, id: &str, column: &str) -> String {
        Connection::open(&self.db)
            .unwrap()
            .query_row(
                &format!("SELECT {column} FROM memories WHERE id=?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }
}

/// An id no memory of a [`Layout`] has.
const UNUSED_ID: &str = "e0000009-0000-4000-8000-000000000009";

// Another program that replaces a memory's row makes SQLite delete the old
// row without its delete triggers: a pattern on it is not marked stale, its
// history has no forget, its conversations go with foreign keys on, and its
// keyword index rows stay (#164). A memory is one row under two keys, so
// the store refuses each statement that would put a row over a memory's id
// or rowid, with foreign keys on and off, names the next step, and changes
// nothing. Giving a memory an id or rowid no memory has still passes.
#[test]
fn replacing_a_memorys_row_is_refused_and_changes_nothing() {
    let layout = Layout::new();
    let (tabs, wrap, pattern) = (&layout.tabs, &layout.wrap, &layout.pattern);
    let tabs_row = layout.rowid(tabs);
    let conn = Connection::open(&layout.db).unwrap();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('memories')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let free_row: i64 = conn
        .query_row("SELECT max(rowid)+100 FROM memories", [], |r| r.get(0))
        .unwrap();
    drop(conn);
    let copied = columns
        .iter()
        .map(|c| match c.as_str() {
            "title" | "content" => "'Indent with spaces'",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(",");
    let all = columns.join(",");
    const INSERTED: &str = "a memory already has this id or rowid; change an existing memory with UPDATE of its columns, never by inserting over its id or rowid";
    const MOVED: &str = "this id or rowid belongs to another memory; change each memory with UPDATE of its columns, keeping its own id and rowid";
    let refused = [
        // Over its id, as the issue's statements do.
        (
            format!(
                "INSERT OR REPLACE INTO memories({all}) SELECT {copied} FROM memories WHERE id='{tabs}'"
            ),
            INSERTED,
        ),
        (
            format!("REPLACE INTO memories({all}) SELECT {copied} FROM memories WHERE id='{tabs}'"),
            INSERTED,
        ),
        (
            format!("UPDATE OR REPLACE memories SET id='{pattern}' WHERE id='{wrap}'"),
            MOVED,
        ),
        // Over its rowid, with an id no memory has.
        (
            format!(
                "INSERT OR REPLACE INTO memories(rowid,id,memory_type,category,title,content) VALUES ({tabs_row},'{UNUSED_ID}','fact','style','Indent with spaces','Indent with spaces')"
            ),
            INSERTED,
        ),
        (
            format!("UPDATE OR REPLACE memories SET rowid={tabs_row} WHERE id='{wrap}'"),
            MOVED,
        ),
    ];
    let before = whole_store(&layout.db);
    for foreign_keys in [false, true] {
        for (sql, next) in &refused {
            let conn = Connection::open(&layout.db).unwrap();
            conn.pragma_update(None, "foreign_keys", foreign_keys)
                .unwrap();
            let refusal = conn.execute(sql, []).map(|_| ()).unwrap_err().to_string();
            assert!(refusal.contains(next), "{sql}: {refusal}");
            drop(conn);
            assert_eq!(
                whole_store(&layout.db),
                before,
                "{sql}, foreign keys {foreign_keys}"
            );
        }
    }
    // A key no memory has passes. Each is rolled back, since a memory moved
    // to another id leaves its conversations behind, which foreign keys
    // refuse; with them off, nothing but the triggers stands in the way.
    for sql in [
        format!("UPDATE memories SET id='{UNUSED_ID}' WHERE id='{wrap}'"),
        format!("UPDATE OR REPLACE memories SET rowid={free_row} WHERE id='{wrap}'"),
        format!(
            "INSERT OR REPLACE INTO memories(rowid,id,memory_type,category,title,content) VALUES ({free_row},'{UNUSED_ID}','fact','style','Sign every commit','Sign every commit')"
        ),
    ] {
        let conn = Connection::open(&layout.db).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=OFF; BEGIN")
            .unwrap();
        assert_eq!(conn.execute(&sql, []).unwrap(), 1, "{sql}");
        conn.execute_batch("ROLLBACK").unwrap();
    }
    assert_eq!(whole_store(&layout.db), before);
}

// user-memory's own writes never put a row over a memory's id or rowid:
// recording inserts a new id, and every change updates a memory in place
// (#164). Each kind passes the refusals: an update, a confirmation, a
// supersede, a merge, an import applied twice from one file, whose
// memories exist the second time and are updated in place, beside one it
// adds, and a forget.
#[test]
fn user_memorys_own_writes_pass_the_refusals_of_a_replaced_row() {
    let layout = Layout::new();
    let (tabs, wrap, pattern) = (&layout.tabs, &layout.wrap, &layout.pattern);
    layout.ok(&["update", tabs, "--content", "Indent with tabs, width 4"]);
    assert_eq!(layout.column(pattern, "status"), "stale");
    let rule = layout.record(&["--content", "Sign every commit", "--origin", "chat/3"]);
    layout.ok(&[
        "record",
        "--type",
        "preference",
        "--category",
        "style",
        "--content",
        "Sign every commit",
        "--confirms",
        &rule,
        "--origin",
        "chat/4",
    ]);
    let spaces = layout.record(&["--content", "Indent with spaces", "--supersedes", tabs]);
    assert_eq!(layout.column(tabs, "status"), "superseded");
    let signing = layout.record(&[
        "--content",
        "Sign each commit with a key",
        "--origin",
        "chat/5",
    ]);
    let merged = layout.record(&[
        "--content",
        "Sign every commit with a key",
        "--supersedes",
        &rule,
        "--supersedes",
        &signing,
        "--merge",
    ]);
    assert_eq!(layout.column(&rule, "superseded_by"), merged);

    let file = layout.dir.path().join("export.json");
    layout.ok(&["export", file.to_str().unwrap()]);
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let memories = document["memories"].as_array_mut().unwrap();
    let mut added = memories
        .iter()
        .find(|m| m["id"] == wrap.as_str())
        .unwrap()
        .clone();
    for m in memories.iter_mut().filter(|m| m["id"] == wrap.as_str()) {
        m["content"] = "Wrap at 80".into();
    }
    added["id"] = UNUSED_ID.into();
    added["content"] = "Keep lines short".into();
    added["title"] = "Keep lines short".into();
    memories.push(added);
    fs::write(&file, document.to_string()).unwrap();
    for _ in 0..2 {
        layout.ok(&[
            "import",
            file.to_str().unwrap(),
            "--apply",
            "--on-conflict",
            "use-file",
        ]);
        assert_eq!(layout.column(wrap, "content"), "Wrap at 80");
        assert_eq!(layout.column(UNUSED_ID, "content"), "Keep lines short");
    }
    // The second import changed a memory the first left as the file says.
    layout.ok(&["update", wrap, "--content", "Wrap at 120"]);
    layout.ok(&[
        "import",
        file.to_str().unwrap(),
        "--apply",
        "--on-conflict",
        "use-file",
    ]);
    assert_eq!(layout.column(wrap, "content"), "Wrap at 80");
    layout.ok(&["forget", &spaces]);
}
