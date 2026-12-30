//! Forward migrations between schema versions. Only setup and
//! `user-memory migrate` run them; servers, the CLI and session hooks refuse
//! a store from an earlier version instead.

use super::{
    repair::problems,
    schema::{self, Found, SCHEMA_VERSION},
    titles::{self, Titles},
};
use anyhow::{Context, Result, bail};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior,
    backup::{Backup, StepResult},
};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Pages copied per step of a backup. Our write lock keeps the store from
/// changing meanwhile, so the step size only trades memory for calls; stores
/// are a few hundred pages.
const COPY_PAGES: std::os::raw::c_int = 256;

/// The earliest schema version that can be migrated; earlier stores are refused.
pub(super) const BASELINE: i64 = 2;

/// Upgrades the store by one version inside the migration transaction.
struct Step {
    /// Refuses, before the backup is taken, a store the step cannot migrate
    /// with the titles given, so a refusal leaves no trace.
    check: fn(&Connection, Option<&Titles>) -> Result<()>,
    apply: fn(&Connection, Option<&Titles>) -> Result<()>,
}

/// `STEPS[i]` turns schema version `BASELINE + i` into `BASELINE + i + 1`.
///
/// Bumping `SCHEMA_VERSION` (the build fails until a step is added here):
/// - Add the step, then `tests/fixtures/schema/vN.sql` (the snapshot test
///   writes it under `target/tmp` for you) and `vN.seed.sql` with rows of
///   every kind valid for version N. Never edit an earlier version's files.
/// - Update the tests that pin version-specific wording or columns on
///   purpose: `a_new_store_is_stamped_with_the_schema_version`,
///   `a_store_from_before_versioning_is_refused_and_left_untouched`,
///   `stores_from_another_version_or_program_are_refused` and
///   `database_contains_only_the_generic_memory_schema` in `tests/memory.rs`.
///
/// Writing a step:
/// - It must leave exactly the schema a fresh store gets. `ALTER TABLE …
///   ADD COLUMN` places the column after the last column, before table
///   constraints, so put it at that place in `SCHEMA` too.
/// - Other table changes rebuild the table: create the new table, copy the
///   rows, drop the old table, rename the new one, then recreate its indexes
///   and triggers. Before renaming, drop the triggers in other tables and
///   the views that name it (SQLite re-parses them on rename) and recreate
///   them afterwards.
/// - `run` turns foreign keys off before `BEGIN IMMEDIATE` and checks them
///   with `pragma_foreign_key_check` before commit. Keep it that way: with
///   them on, dropping `memories` cascade-deletes every conversation and
///   distinct pair.
/// - Triggers stay on, so a step that updates memories also changes
///   `updated_at` and stales dependent patterns; the migration test
///   compares those columns.
const STEPS: &[Step] = &[
    Step {
        check: v3_titles,
        apply: to_v3,
    },
    Step {
        check: always,
        apply: to_v4,
    },
    Step {
        check: always,
        apply: to_v5,
    },
    Step {
        check: always,
        apply: to_v6,
    },
    Step {
        check: always,
        apply: to_v7,
    },
    Step {
        check: always,
        apply: to_v8,
    },
    Step {
        check: always,
        apply: to_v9,
    },
    Step {
        check: always,
        apply: to_v10,
    },
    Step {
        check: always,
        apply: to_v11,
    },
    Step {
        check: always,
        apply: to_v12,
    },
    Step {
        check: always,
        apply: to_v13,
    },
    Step {
        check: always,
        apply: to_v14,
    },
    Step {
        check: always,
        apply: to_v15,
    },
    Step {
        check: always,
        apply: to_v16,
    },
    Step {
        check: always,
        apply: to_v17,
    },
    Step {
        check: always,
        apply: to_v18,
    },
    Step {
        check: always,
        apply: to_v19,
    },
];

/// Version 19 gives each memory its guard (#371): `guard`, a JSON list of
/// entries as the agent wrote them, `[]` when no step can show the rule
/// broken, and null while nobody has said, as in every migrated memory: an
/// agent is asked for it when it next reads the rule. The triggers that
/// list a memory's columns gain it: the history keeps the replaced guard,
/// a change of it counts as a change for the session hooks, and it starts
/// a note's hold count again. The keyword index does not hold it: its
/// words are of steps, not of what the memory says. The SQL is written out
/// as it was at version 19.
fn to_v19(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE memories ADD COLUMN guard TEXT CHECK(guard IS NULL OR (json_valid(guard) AND json_type(guard)='array'));
DROP TRIGGER memory_event_changed;
CREATE TRIGGER memory_event_changed AFTER UPDATE ON memories BEGIN
    UPDATE memory_events SET last_at=CURRENT_TIMESTAMP,count=count+1,
        origin=coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),origin),
        client=coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL
    AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import')
    AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
        IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard)
    AND (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id));
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.id,
        CASE
            WHEN (SELECT op FROM memory_writer WHERE id=1)='import' THEN 'import'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard) THEN 'confirm'
            WHEN NEW.status='stale' AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard) THEN 'stale'
            WHEN NEW.status='superseded' AND OLD.status IS NOT 'superseded' THEN 'supersede'
            WHEN OLD.status='superseded' AND NEW.status IS NOT 'superseded' THEN 'revive'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard)
                AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='update' AND subject=NEW.id) THEN 'move'
            ELSE 'update'
        END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        CASE WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
            IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard) THEN NULL
        ELSE json_remove(json_object(
            'type',OLD.memory_type,'category',OLD.category,'context',OLD.context,'title',OLD.title,
            'content',OLD.content,'reason',OLD.reason,'scope',OLD.scope,'project',OLD.project,
            'source',OLD.source,'status',OLD.status,'evidence',OLD.evidence,
            'evidence_ids',CASE WHEN json_valid(OLD.evidence_ids) THEN json(OLD.evidence_ids) ELSE OLD.evidence_ids END,
            'superseded_by',OLD.superseded_by,
            'until',json_object('kind',OLD.until_kind,'value',OLD.until_value,'project',OLD.until_project),
            'applies_to',CASE WHEN json_valid(OLD.applies_to) THEN json(OLD.applies_to) ELSE OLD.applies_to END,
            'guard',CASE WHEN json_valid(OLD.guard) THEN json(OLD.guard) ELSE OLD.guard END),
            CASE WHEN OLD.memory_type IS NEW.memory_type THEN '$.type' ELSE '$._' END,
            CASE WHEN OLD.category IS NEW.category THEN '$.category' ELSE '$._' END,
            CASE WHEN OLD.context IS NEW.context THEN '$.context' ELSE '$._' END,
            CASE WHEN OLD.title IS NEW.title THEN '$.title' ELSE '$._' END,
            CASE WHEN OLD.content IS NEW.content THEN '$.content' ELSE '$._' END,
            CASE WHEN OLD.reason IS NEW.reason THEN '$.reason' ELSE '$._' END,
            CASE WHEN OLD.scope IS NEW.scope THEN '$.scope' ELSE '$._' END,
            CASE WHEN OLD.project IS NEW.project THEN '$.project' ELSE '$._' END,
            CASE WHEN OLD.source IS NEW.source THEN '$.source' ELSE '$._' END,
            CASE WHEN OLD.status IS NEW.status THEN '$.status' ELSE '$._' END,
            CASE WHEN OLD.evidence IS NEW.evidence THEN '$.evidence' ELSE '$._' END,
            CASE WHEN OLD.evidence_ids IS NEW.evidence_ids THEN '$.evidence_ids' ELSE '$._' END,
            CASE WHEN OLD.superseded_by IS NEW.superseded_by THEN '$.superseded_by' ELSE '$._' END,
            CASE WHEN (OLD.until_kind,OLD.until_value,OLD.until_project) IS (NEW.until_kind,NEW.until_value,NEW.until_project) THEN '$.until' ELSE '$._' END,
            CASE WHEN OLD.applies_to IS NEW.applies_to THEN '$.applies_to' ELSE '$._' END,
            CASE WHEN OLD.guard IS NEW.guard THEN '$.guard' ELSE '$._' END)
        END
    WHERE (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard)
        IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard)
    OR (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at AND EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import'))
    OR ((OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id))
        AND NOT EXISTS (SELECT 1 FROM memory_events WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL));
END;
DROP TRIGGER memory_change_updated;
CREATE TRIGGER memory_change_updated AFTER UPDATE OF memory_type,category,context,title,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,until_kind,until_value,until_project,applies_to,guard ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to,OLD.guard) IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to,NEW.guard) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
DROP TRIGGER memory_use_reset;
CREATE TRIGGER memory_use_reset AFTER UPDATE ON memories
WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.applies_to IS NOT OLD.applies_to OR NEW.guard IS NOT OLD.guard OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at BEGIN
    INSERT INTO hold_reset(memory,seq,passages) SELECT NEW.id,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.applies_to IS NOT OLD.applies_to OR NEW.guard IS NOT OLD.guard OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at THEN clock END,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context THEN clock END
    FROM (SELECT coalesce((SELECT seq FROM use_clock WHERE id=1),0) AS clock) WHERE true
    ON CONFLICT(memory) DO UPDATE SET seq=coalesce(excluded.seq,seq),passages=coalesce(excluded.passages,passages);
END;",
    )?;
    Ok(())
}

/// Version 18 keeps the user's choice that a memory needs no targets
/// (#326): `memory_no_targets`, cleared when the memory's targets are set,
/// and the history's `no_targets` event, which its check lists, so the
/// events table is rebuilt with its rows and its triggers. No memory is
/// written. The SQL is written out as it was at version 18.
fn to_v18(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE memory_no_targets (
    memory TEXT PRIMARY KEY NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) WITHOUT ROWID;
DROP TRIGGER memory_event_recorded;
DROP TRIGGER memory_event_changed;
DROP TRIGGER memory_event_forgotten;
DROP TRIGGER memory_event_origin_removed;
DROP TRIGGER memory_event_distinct;
DROP TRIGGER memory_event_ended;
DROP TRIGGER memory_event_reopened;
CREATE TABLE memory_events_v18 (
    seq INTEGER PRIMARY KEY,
    memory_id TEXT NOT NULL,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    count INTEGER NOT NULL DEFAULT 1 CHECK(count >= 1),
    op TEXT NOT NULL CHECK(op IN ('record','confirm','update','supersede','merge','forget','import','revive','distinct','stale','move','origin_removed','ended','reopened','no_targets')),
    origin TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    before TEXT CHECK(before IS NULL OR json_valid(before)),
    imported TEXT
);
INSERT INTO memory_events_v18 SELECT * FROM memory_events;
DROP TABLE memory_events;
ALTER TABLE memory_events_v18 RENAME TO memory_events;
CREATE INDEX memory_events_by_memory ON memory_events(memory_id, seq);
CREATE TRIGGER memory_event_recorded AFTER INSERT ON memories BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    VALUES (NEW.id,
        CASE (SELECT op FROM memory_writer WHERE id=1) WHEN 'merge' THEN 'merge' WHEN 'import' THEN 'import' ELSE 'record' END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_changed AFTER UPDATE ON memories BEGIN
    UPDATE memory_events SET last_at=CURRENT_TIMESTAMP,count=count+1,
        origin=coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),origin),
        client=coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL
    AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import')
    AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
        IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
    AND (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id));
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.id,
        CASE
            WHEN (SELECT op FROM memory_writer WHERE id=1)='import' THEN 'import'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN 'confirm'
            WHEN NEW.status='stale' AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN 'stale'
            WHEN NEW.status='superseded' AND OLD.status IS NOT 'superseded' THEN 'supersede'
            WHEN OLD.status='superseded' AND NEW.status IS NOT 'superseded' THEN 'revive'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
                AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='update' AND subject=NEW.id) THEN 'move'
            ELSE 'update'
        END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        CASE WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
            IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN NULL
        ELSE json_remove(json_object(
            'type',OLD.memory_type,'category',OLD.category,'context',OLD.context,'title',OLD.title,
            'content',OLD.content,'reason',OLD.reason,'scope',OLD.scope,'project',OLD.project,
            'source',OLD.source,'status',OLD.status,'evidence',OLD.evidence,
            'evidence_ids',CASE WHEN json_valid(OLD.evidence_ids) THEN json(OLD.evidence_ids) ELSE OLD.evidence_ids END,
            'superseded_by',OLD.superseded_by,
            'until',json_object('kind',OLD.until_kind,'value',OLD.until_value,'project',OLD.until_project),
            'applies_to',CASE WHEN json_valid(OLD.applies_to) THEN json(OLD.applies_to) ELSE OLD.applies_to END),
            CASE WHEN OLD.memory_type IS NEW.memory_type THEN '$.type' ELSE '$._' END,
            CASE WHEN OLD.category IS NEW.category THEN '$.category' ELSE '$._' END,
            CASE WHEN OLD.context IS NEW.context THEN '$.context' ELSE '$._' END,
            CASE WHEN OLD.title IS NEW.title THEN '$.title' ELSE '$._' END,
            CASE WHEN OLD.content IS NEW.content THEN '$.content' ELSE '$._' END,
            CASE WHEN OLD.reason IS NEW.reason THEN '$.reason' ELSE '$._' END,
            CASE WHEN OLD.scope IS NEW.scope THEN '$.scope' ELSE '$._' END,
            CASE WHEN OLD.project IS NEW.project THEN '$.project' ELSE '$._' END,
            CASE WHEN OLD.source IS NEW.source THEN '$.source' ELSE '$._' END,
            CASE WHEN OLD.status IS NEW.status THEN '$.status' ELSE '$._' END,
            CASE WHEN OLD.evidence IS NEW.evidence THEN '$.evidence' ELSE '$._' END,
            CASE WHEN OLD.evidence_ids IS NEW.evidence_ids THEN '$.evidence_ids' ELSE '$._' END,
            CASE WHEN OLD.superseded_by IS NEW.superseded_by THEN '$.superseded_by' ELSE '$._' END,
            CASE WHEN (OLD.until_kind,OLD.until_value,OLD.until_project) IS (NEW.until_kind,NEW.until_value,NEW.until_project) THEN '$.until' ELSE '$._' END,
            CASE WHEN OLD.applies_to IS NEW.applies_to THEN '$.applies_to' ELSE '$._' END)
        END
    WHERE (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
        IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
    OR (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at AND EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import'))
    OR ((OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id))
        AND NOT EXISTS (SELECT 1 FROM memory_events WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL));
END;
CREATE TRIGGER memory_event_forgotten AFTER DELETE ON memories BEGIN
    UPDATE memory_events SET origin='',client='',before=NULL,imported=NULL WHERE memory_id=OLD.id;
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.id,'forget',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_origin_removed AFTER DELETE ON memory_origins
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.memory_id,'origin_removed',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_distinct AFTER INSERT ON memory_distinct BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    SELECT value,'distinct',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    FROM (SELECT NEW.a AS value UNION ALL SELECT NEW.b);
END;
CREATE TRIGGER memory_event_ended AFTER INSERT ON memory_ended BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.memory_id,'ended',coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),NEW.origin),coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        json_object('until',json_object('kind',until_kind,'value',until_value,'project',until_project),'how',NEW.how,'evidence',NEW.evidence)
    FROM memories WHERE id=NEW.memory_id;
END;
CREATE TRIGGER memory_event_reopened AFTER DELETE ON memory_ended
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT OLD.memory_id,'reopened',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        json_object('until',json_object('kind',until_kind,'value',until_value,'project',until_project),'ended_at',OLD.ended_at,'how',OLD.how,'evidence',OLD.evidence,'origin',OLD.origin)
    FROM memories WHERE id=OLD.memory_id;
END;
CREATE TRIGGER memory_no_targets_cleared AFTER UPDATE OF applies_to ON memories
WHEN NEW.applies_to != '[]' BEGIN
    DELETE FROM memory_no_targets WHERE memory=NEW.id;
END;
CREATE TRIGGER memory_event_no_targets AFTER INSERT ON memory_no_targets BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    VALUES (NEW.memory,'no_targets',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;",
    )?;
    Ok(())
}

/// Version 17 gives each memory its targets (#326): `applies_to`, a JSON
/// list of `{"command": …}` and `{"path": …}` objects in their stored
/// form, `[]` for a memory matched by its text, as every migrated memory
/// is. No memory gets targets here: they are the recording agent's
/// reading, which only a write with the user's yes adds. The triggers that
/// list a memory's columns gain it: the history keeps the replaced
/// targets, a change of them counts as a change for the session hooks,
/// it starts a note's hold count again, and it queues the memory for the
/// keyword index, which matches targets. The SQL is written out as it was
/// at version 17.
fn to_v17(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE memories ADD COLUMN applies_to TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(applies_to) AND json_type(applies_to)='array');
DROP TRIGGER search_changed;
CREATE TRIGGER search_changed AFTER UPDATE ON memories BEGIN
    UPDATE search_keys SET id=NEW.id,memory_type=NEW.memory_type,category=NEW.category,scope=NEW.scope,project=NEW.project,source=NEW.source,status=NEW.status,updated_at=NEW.updated_at WHERE id=OLD.id;
    INSERT INTO search_pending(key) SELECT key FROM search_keys WHERE id=NEW.id AND (NEW.memory_type IS NOT OLD.memory_type OR NEW.category IS NOT OLD.category OR NEW.title IS NOT OLD.title OR NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.reason IS NOT OLD.reason OR NEW.evidence IS NOT OLD.evidence OR NEW.applies_to IS NOT OLD.applies_to) ON CONFLICT(key) DO NOTHING;
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
DROP TRIGGER memory_event_changed;
CREATE TRIGGER memory_event_changed AFTER UPDATE ON memories BEGIN
    UPDATE memory_events SET last_at=CURRENT_TIMESTAMP,count=count+1,
        origin=coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),origin),
        client=coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL
    AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import')
    AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
        IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
    AND (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id));
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.id,
        CASE
            WHEN (SELECT op FROM memory_writer WHERE id=1)='import' THEN 'import'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN 'confirm'
            WHEN NEW.status='stale' AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN 'stale'
            WHEN NEW.status='superseded' AND OLD.status IS NOT 'superseded' THEN 'supersede'
            WHEN OLD.status='superseded' AND NEW.status IS NOT 'superseded' THEN 'revive'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
                AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='update' AND subject=NEW.id) THEN 'move'
            ELSE 'update'
        END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        CASE WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
            IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) THEN NULL
        ELSE json_remove(json_object(
            'type',OLD.memory_type,'category',OLD.category,'context',OLD.context,'title',OLD.title,
            'content',OLD.content,'reason',OLD.reason,'scope',OLD.scope,'project',OLD.project,
            'source',OLD.source,'status',OLD.status,'evidence',OLD.evidence,
            'evidence_ids',CASE WHEN json_valid(OLD.evidence_ids) THEN json(OLD.evidence_ids) ELSE OLD.evidence_ids END,
            'superseded_by',OLD.superseded_by,
            'until',json_object('kind',OLD.until_kind,'value',OLD.until_value,'project',OLD.until_project),
            'applies_to',CASE WHEN json_valid(OLD.applies_to) THEN json(OLD.applies_to) ELSE OLD.applies_to END),
            CASE WHEN OLD.memory_type IS NEW.memory_type THEN '$.type' ELSE '$._' END,
            CASE WHEN OLD.category IS NEW.category THEN '$.category' ELSE '$._' END,
            CASE WHEN OLD.context IS NEW.context THEN '$.context' ELSE '$._' END,
            CASE WHEN OLD.title IS NEW.title THEN '$.title' ELSE '$._' END,
            CASE WHEN OLD.content IS NEW.content THEN '$.content' ELSE '$._' END,
            CASE WHEN OLD.reason IS NEW.reason THEN '$.reason' ELSE '$._' END,
            CASE WHEN OLD.scope IS NEW.scope THEN '$.scope' ELSE '$._' END,
            CASE WHEN OLD.project IS NEW.project THEN '$.project' ELSE '$._' END,
            CASE WHEN OLD.source IS NEW.source THEN '$.source' ELSE '$._' END,
            CASE WHEN OLD.status IS NEW.status THEN '$.status' ELSE '$._' END,
            CASE WHEN OLD.evidence IS NEW.evidence THEN '$.evidence' ELSE '$._' END,
            CASE WHEN OLD.evidence_ids IS NEW.evidence_ids THEN '$.evidence_ids' ELSE '$._' END,
            CASE WHEN OLD.superseded_by IS NEW.superseded_by THEN '$.superseded_by' ELSE '$._' END,
            CASE WHEN (OLD.until_kind,OLD.until_value,OLD.until_project) IS (NEW.until_kind,NEW.until_value,NEW.until_project) THEN '$.until' ELSE '$._' END,
            CASE WHEN OLD.applies_to IS NEW.applies_to THEN '$.applies_to' ELSE '$._' END)
        END
    WHERE (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to)
        IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to)
    OR (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at AND EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import'))
    OR ((OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id))
        AND NOT EXISTS (SELECT 1 FROM memory_events WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL));
END;
DROP TRIGGER memory_change_updated;
CREATE TRIGGER memory_change_updated AFTER UPDATE OF memory_type,category,context,title,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,until_kind,until_value,until_project,applies_to ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project,OLD.applies_to) IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project,NEW.applies_to) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
DROP TRIGGER memory_use_reset;
CREATE TRIGGER memory_use_reset AFTER UPDATE ON memories
WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.applies_to IS NOT OLD.applies_to OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at BEGIN
    INSERT INTO hold_reset(memory,seq,passages) SELECT NEW.id,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.applies_to IS NOT OLD.applies_to OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at THEN clock END,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context THEN clock END
    FROM (SELECT coalesce((SELECT seq FROM use_clock WHERE id=1),0) AS clock) WHERE true
    ON CONFLICT(memory) DO UPDATE SET seq=coalesce(excluded.seq,seq),passages=coalesce(excluded.passages,passages);
END;",
    )?;
    Ok(())
}

/// Version 16 refuses replacing a memory's row (#164): `memory_not_replaced`
/// refuses an insert of an id or rowid a memory has, and
/// `memory_key_not_taken` an update that gives a memory another's id or
/// rowid, since the row a `REPLACE` conflict deletes skips every delete
/// trigger. Before an insert that gives no rowid, `NEW.rowid` is undefined
/// by SQLite's docs, -1 in every version tested; any value that isn't a
/// live memory's rowid passes, and every insert in the tests would fail if
/// that changed. Only triggers are added,
/// so no row is written and a store whose rows were replaced before keeps
/// them as they are. No later step may copy memories into a table that has
/// these triggers: a step that rebuilds `memories` creates them after the
/// copy, as the rebuild's other triggers are. The SQL is written out as it
/// was at version 16.
fn to_v16(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TRIGGER memory_not_replaced BEFORE INSERT ON memories
WHEN EXISTS (SELECT 1 FROM memories WHERE id=NEW.id OR rowid=NEW.rowid) BEGIN
    SELECT RAISE(ABORT, 'memories: a memory already has this id or rowid; change an existing memory with UPDATE of its columns, never by inserting over its id or rowid');
END;
CREATE TRIGGER memory_key_not_taken BEFORE UPDATE OF id,rowid ON memories
WHEN (NEW.id IS NOT OLD.id AND EXISTS (SELECT 1 FROM memories WHERE id=NEW.id))
    OR (NEW.rowid IS NOT OLD.rowid AND EXISTS (SELECT 1 FROM memories WHERE rowid=NEW.rowid)) BEGIN
    SELECT RAISE(ABORT, 'memories: this id or rowid belongs to another memory; change each memory with UPDATE of its columns, keeping its own id and rowid');
END;",
    )?;
    Ok(())
}

/// Version 14 orders the writes of use (#240): `memory_use` gains `seq`,
/// `use_clock` hands it out, and `hold_reset` with its trigger
/// `memory_use_reset` marks where a memory's hold and passage counts start
/// again, so readers order by write instead of by `at`'s whole seconds.
/// The hold count starts again at a change of what the note says or when it
/// applies (content, context, condition, scope or project) or at a
/// confirmation, so a reset errs toward holding.
/// The table is rebuilt with its rows, each given a seq in `at` order, ties
/// by memory then origin, and the clock starts after the largest. Each
/// memory with use gets the resets its rows' times gave before: the largest
/// seq written before the second of its latest change (or confirmation,
/// for the hold count). Rows of that same second keep counting as after
/// it, as they did, so no count changes at the upgrade. The SQL is written
/// out as it was at version 14.
fn to_v14(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE memory_use_v14 (
    memory TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    project TEXT NOT NULL CHECK(length(project) BETWEEN 1 AND 240),
    origin TEXT NOT NULL CHECK(length(origin) BETWEEN 1 AND 240),
    at TEXT NOT NULL,
    read INTEGER NOT NULL CHECK(read IN (0,1)),
    recorded INTEGER NOT NULL CHECK(recorded IN (0,1)),
    shown INTEGER NOT NULL CHECK(shown IN (0,1)),
    held INTEGER CHECK(held IN (0,1)),
    overridden INTEGER CHECK(overridden IN (0,1)),
    passage INTEGER CHECK(passage >= 0),
    seq INTEGER NOT NULL CHECK(seq > 0),
    PRIMARY KEY(memory, project, origin)
) WITHOUT ROWID;
INSERT INTO memory_use_v14 SELECT memory,project,origin,at,read,recorded,shown,held,overridden,passage,
    row_number() OVER (ORDER BY julianday(at),memory,origin) FROM memory_use;
DROP TABLE memory_use;
ALTER TABLE memory_use_v14 RENAME TO memory_use;
CREATE INDEX memory_use_by_project ON memory_use(project, origin);
CREATE TABLE use_clock (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    seq INTEGER NOT NULL CHECK(seq > 0)
);
INSERT INTO use_clock SELECT 1,max(seq) FROM memory_use HAVING max(seq) IS NOT NULL;
CREATE TABLE hold_reset (
    memory TEXT PRIMARY KEY NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    seq INTEGER CHECK(seq >= 0),
    passages INTEGER CHECK(passages >= 0)
) WITHOUT ROWID;
INSERT INTO hold_reset(memory,seq,passages) SELECT * FROM (SELECT m.id AS memory,
    (SELECT max(u.seq) FROM memory_use u WHERE u.memory=m.id AND julianday(u.at)<julianday(max(m.updated_at,coalesce(m.last_confirmed_at,m.updated_at)))) AS seq,
    (SELECT max(u.seq) FROM memory_use u WHERE u.memory=m.id AND u.at<m.updated_at) AS passages
    FROM memories m WHERE m.id IN (SELECT memory FROM memory_use)) WHERE seq IS NOT NULL OR passages IS NOT NULL;
CREATE TRIGGER memory_use_reset AFTER UPDATE ON memories
WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at BEGIN
    INSERT INTO hold_reset(memory,seq,passages) SELECT NEW.id,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.until_kind IS NOT OLD.until_kind OR NEW.until_value IS NOT OLD.until_value OR NEW.until_project IS NOT OLD.until_project OR NEW.scope IS NOT OLD.scope OR NEW.project IS NOT OLD.project OR NEW.last_confirmed_at IS NOT OLD.last_confirmed_at THEN clock END,
        CASE WHEN NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context THEN clock END
    FROM (SELECT coalesce((SELECT seq FROM use_clock WHERE id=1),0) AS clock) WHERE true
    ON CONFLICT(memory) DO UPDATE SET seq=coalesce(excluded.seq,seq),passages=coalesce(excluded.passages,passages);
END;",
    )?;
    Ok(())
}

/// Version 15 keeps similar vector pairs between reviews (#245):
/// `memory_pairs`, `memory_pairs_state`, `memory_pairs_saved` and the
/// triggers on `memory_vectors` that keep them in step. Nothing is
/// filled: a stored vector has no row in `memory_pairs_saved` until it is
/// saved again, and with no state kept the first review compares every
/// pair and keeps what it finds, so migrating stays as fast as before. The
/// SQL is written out as it was at version 15.
fn to_v15(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE memory_pairs (
    a TEXT NOT NULL,
    b TEXT NOT NULL,
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    PRIMARY KEY(a, b, model, dimensions),
    CHECK(a < b)
) WITHOUT ROWID;
CREATE INDEX memory_pairs_by_b ON memory_pairs(b);
CREATE TABLE memory_pairs_state (
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    length INTEGER NOT NULL CHECK(length > 0),
    floor REAL NOT NULL,
    PRIMARY KEY(model, dimensions, length)
) WITHOUT ROWID;
CREATE TABLE memory_pairs_saved (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    compared INTEGER NOT NULL DEFAULT 0 CHECK(compared IN (0, 1))
);
CREATE INDEX memory_pairs_due ON memory_pairs_saved(model, dimensions) WHERE compared=0;
CREATE TRIGGER memory_pairs_vector_inserted AFTER INSERT ON memory_vectors BEGIN
    DELETE FROM memory_pairs WHERE a=NEW.id OR b=NEW.id;
    DELETE FROM memory_pairs_saved WHERE id=NEW.id;
    INSERT INTO memory_pairs_saved(id,model,dimensions) VALUES (NEW.id,NEW.model,NEW.dimensions);
END;
CREATE TRIGGER memory_pairs_vector_changed AFTER UPDATE ON memory_vectors BEGIN
    DELETE FROM memory_pairs WHERE a=OLD.id OR b=OLD.id OR a=NEW.id OR b=NEW.id;
    DELETE FROM memory_pairs_saved WHERE id=OLD.id OR id=NEW.id;
    INSERT INTO memory_pairs_saved(id,model,dimensions) VALUES (NEW.id,NEW.model,NEW.dimensions);
END;
CREATE TRIGGER memory_pairs_vector_deleted AFTER DELETE ON memory_vectors BEGIN
    DELETE FROM memory_pairs WHERE a=OLD.id OR b=OLD.id;
    DELETE FROM memory_pairs_saved WHERE id=OLD.id;
END;",
    )?;
    Ok(())
}

/// Version 13 lets a memory hold until a condition (#121): the three
/// `until_*` columns, `memory_ended` and its trigger that stales the
/// patterns citing an ended memory, `out_of_force` (ended or past its
/// date, with a partial index on dates) and `live_memories`, what is in
/// force.
/// The history's operations gain `ended` and `reopened`, which its check
/// lists, so the events table is rebuilt with its rows and its triggers,
/// and the history and the change counter watch the new columns. No
/// memory is written: every memory holds without a condition. The SQL is
/// written out as it was at version 13.
fn to_v13(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE memories ADD COLUMN until_kind TEXT NOT NULL DEFAULT '' CHECK(until_kind IN ('','date','tag','text'));
ALTER TABLE memories ADD COLUMN until_value TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN until_project TEXT NOT NULL DEFAULT '' CHECK((until_kind='' AND until_value='' AND until_project='') OR (until_kind='date' AND until_value GLOB '[0-9][0-9][0-9][0-9]-[01][0-9]-[0-3][0-9]T[0-2][0-9]:[0-5][0-9]:[0-5][0-9]Z' AND until_project='') OR (until_kind='tag' AND length(until_value) BETWEEN 1 AND 255 AND length(until_project) BETWEEN 1 AND 240) OR (until_kind='text' AND length(until_value) BETWEEN 1 AND 120 AND until_project=''));
CREATE TABLE memory_ended (
    memory_id TEXT PRIMARY KEY NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    ended_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    how TEXT NOT NULL CHECK(how IN ('tag','evidence')),
    evidence TEXT NOT NULL CHECK(length(evidence) BETWEEN 1 AND 2000),
    origin TEXT NOT NULL DEFAULT ''
);
CREATE TRIGGER memory_support_ended AFTER INSERT ON memory_ended BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=NEW.memory_id);
END;
CREATE INDEX memories_until_date ON memories(until_value) WHERE until_kind='date';
CREATE VIEW out_of_force AS SELECT memory_id AS id FROM memory_ended
UNION ALL SELECT id FROM memories WHERE until_kind='date' AND until_value<=strftime('%Y-%m-%dT%H:%M:%SZ','now');
CREATE VIEW live_memories AS SELECT rowid AS rowid, * FROM memories WHERE memories.status IN ('confirmed','tentative') AND memories.id NOT IN (SELECT id FROM out_of_force);
DROP TRIGGER memory_event_recorded;
DROP TRIGGER memory_event_changed;
DROP TRIGGER memory_event_forgotten;
DROP TRIGGER memory_event_origin_removed;
DROP TRIGGER memory_event_distinct;
CREATE TABLE memory_events_v13 (
    seq INTEGER PRIMARY KEY,
    memory_id TEXT NOT NULL,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    count INTEGER NOT NULL DEFAULT 1 CHECK(count >= 1),
    op TEXT NOT NULL CHECK(op IN ('record','confirm','update','supersede','merge','forget','import','revive','distinct','stale','move','origin_removed','ended','reopened')),
    origin TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    before TEXT CHECK(before IS NULL OR json_valid(before)),
    imported TEXT
);
INSERT INTO memory_events_v13 SELECT * FROM memory_events;
DROP TABLE memory_events;
ALTER TABLE memory_events_v13 RENAME TO memory_events;
CREATE INDEX memory_events_by_memory ON memory_events(memory_id, seq);
CREATE TRIGGER memory_event_recorded AFTER INSERT ON memories BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    VALUES (NEW.id,
        CASE (SELECT op FROM memory_writer WHERE id=1) WHEN 'merge' THEN 'merge' WHEN 'import' THEN 'import' ELSE 'record' END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_changed AFTER UPDATE ON memories BEGIN
    UPDATE memory_events SET last_at=CURRENT_TIMESTAMP,count=count+1,
        origin=coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),origin),
        client=coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL
    AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import')
    AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
        IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project)
    AND (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id));
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.id,
        CASE
            WHEN (SELECT op FROM memory_writer WHERE id=1)='import' THEN 'import'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project) THEN 'confirm'
            WHEN NEW.status='stale' AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project) THEN 'stale'
            WHEN NEW.status='superseded' AND OLD.status IS NOT 'superseded' THEN 'supersede'
            WHEN OLD.status='superseded' AND NEW.status IS NOT 'superseded' THEN 'revive'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project)
                AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='update' AND subject=NEW.id) THEN 'move'
            ELSE 'update'
        END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        CASE WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
            IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project) THEN NULL
        ELSE json_remove(json_object(
            'type',OLD.memory_type,'category',OLD.category,'context',OLD.context,'title',OLD.title,
            'content',OLD.content,'reason',OLD.reason,'scope',OLD.scope,'project',OLD.project,
            'source',OLD.source,'status',OLD.status,'evidence',OLD.evidence,
            'evidence_ids',CASE WHEN json_valid(OLD.evidence_ids) THEN json(OLD.evidence_ids) ELSE OLD.evidence_ids END,
            'superseded_by',OLD.superseded_by,
            'until',json_object('kind',OLD.until_kind,'value',OLD.until_value,'project',OLD.until_project)),
            CASE WHEN OLD.memory_type IS NEW.memory_type THEN '$.type' ELSE '$._' END,
            CASE WHEN OLD.category IS NEW.category THEN '$.category' ELSE '$._' END,
            CASE WHEN OLD.context IS NEW.context THEN '$.context' ELSE '$._' END,
            CASE WHEN OLD.title IS NEW.title THEN '$.title' ELSE '$._' END,
            CASE WHEN OLD.content IS NEW.content THEN '$.content' ELSE '$._' END,
            CASE WHEN OLD.reason IS NEW.reason THEN '$.reason' ELSE '$._' END,
            CASE WHEN OLD.scope IS NEW.scope THEN '$.scope' ELSE '$._' END,
            CASE WHEN OLD.project IS NEW.project THEN '$.project' ELSE '$._' END,
            CASE WHEN OLD.source IS NEW.source THEN '$.source' ELSE '$._' END,
            CASE WHEN OLD.status IS NEW.status THEN '$.status' ELSE '$._' END,
            CASE WHEN OLD.evidence IS NEW.evidence THEN '$.evidence' ELSE '$._' END,
            CASE WHEN OLD.evidence_ids IS NEW.evidence_ids THEN '$.evidence_ids' ELSE '$._' END,
            CASE WHEN OLD.superseded_by IS NEW.superseded_by THEN '$.superseded_by' ELSE '$._' END,
            CASE WHEN (OLD.until_kind,OLD.until_value,OLD.until_project) IS (NEW.until_kind,NEW.until_value,NEW.until_project) THEN '$.until' ELSE '$._' END)
        END
    WHERE (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project)
        IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project)
    OR (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at AND EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import'))
    OR ((OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id))
        AND NOT EXISTS (SELECT 1 FROM memory_events WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL));
END;
CREATE TRIGGER memory_event_forgotten AFTER DELETE ON memories BEGIN
    UPDATE memory_events SET origin='',client='',before=NULL,imported=NULL WHERE memory_id=OLD.id;
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.id,'forget',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_origin_removed AFTER DELETE ON memory_origins
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.memory_id,'origin_removed',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_distinct AFTER INSERT ON memory_distinct BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    SELECT value,'distinct',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    FROM (SELECT NEW.a AS value UNION ALL SELECT NEW.b);
END;
CREATE TRIGGER memory_event_ended AFTER INSERT ON memory_ended BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.memory_id,'ended',coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),NEW.origin),coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        json_object('until',json_object('kind',until_kind,'value',until_value,'project',until_project),'how',NEW.how,'evidence',NEW.evidence)
    FROM memories WHERE id=NEW.memory_id;
END;
CREATE TRIGGER memory_event_reopened AFTER DELETE ON memory_ended
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT OLD.memory_id,'reopened',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        json_object('until',json_object('kind',until_kind,'value',until_value,'project',until_project),'ended_at',OLD.ended_at,'how',OLD.how,'evidence',OLD.evidence,'origin',OLD.origin)
    FROM memories WHERE id=OLD.memory_id;
END;
DROP TRIGGER memory_change_updated;
CREATE TRIGGER memory_change_updated AFTER UPDATE OF memory_type,category,context,title,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,until_kind,until_value,until_project ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by,OLD.until_kind,OLD.until_value,OLD.until_project) IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by,NEW.until_kind,NEW.until_value,NEW.until_project) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
CREATE TRIGGER memory_change_ended AFTER INSERT ON memory_ended BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.memory_id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
CREATE TRIGGER memory_change_reopened AFTER DELETE ON memory_ended
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT OLD.memory_id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;",
    )?;
    Ok(())
}

/// Version 12 records which memories each session used (#123): the
/// `memory_use` table and its index. No row is written: a migrated store
/// has no use yet, and the index keeps its order until sessions write
/// some. The SQL is written out as it was at version 12.
fn to_v12(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE memory_use (
    memory TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    project TEXT NOT NULL CHECK(length(project) BETWEEN 1 AND 240),
    origin TEXT NOT NULL CHECK(length(origin) BETWEEN 1 AND 240),
    at TEXT NOT NULL,
    read INTEGER NOT NULL CHECK(read IN (0,1)),
    recorded INTEGER NOT NULL CHECK(recorded IN (0,1)),
    shown INTEGER NOT NULL CHECK(shown IN (0,1)),
    held INTEGER CHECK(held IN (0,1)),
    overridden INTEGER CHECK(overridden IN (0,1)),
    passage INTEGER CHECK(passage >= 0),
    PRIMARY KEY(memory, project, origin)
) WITHOUT ROWID;
CREATE INDEX memory_use_by_project ON memory_use(project, origin);",
    )?;
    Ok(())
}

/// Version 11 queues a changed memory for the keyword index by an upsert,
/// which an update's own conflict clause (`UPDATE OR ABORT`) cannot turn
/// into a failure when the memory is queued already. Only the trigger is
/// replaced; no row is written. The SQL is written out as it was at
/// version 11.
fn to_v11(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER search_changed;
CREATE TRIGGER search_changed AFTER UPDATE ON memories BEGIN
    UPDATE search_keys SET id=NEW.id,memory_type=NEW.memory_type,category=NEW.category,scope=NEW.scope,project=NEW.project,source=NEW.source,status=NEW.status,updated_at=NEW.updated_at WHERE id=OLD.id;
    INSERT INTO search_pending(key) SELECT key FROM search_keys WHERE id=NEW.id AND (NEW.memory_type IS NOT OLD.memory_type OR NEW.category IS NOT OLD.category OR NEW.title IS NOT OLD.title OR NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.reason IS NOT OLD.reason OR NEW.evidence IS NOT OLD.evidence) ON CONFLICT(key) DO NOTHING;
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;",
    )?;
    Ok(())
}

/// Version 10 counts the store's changes: the store's id and its latest
/// change, one row per memory changed since, and the triggers that count
/// each change in the commit that makes it (`changes.rs`). No memory is
/// written: a migrated store has changed nothing yet, and its new id makes
/// every session read it whole once. The SQL is written out as it was at
/// version 10.
fn to_v10(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE store_changes (
    id INTEGER PRIMARY KEY CHECK(id=1),
    store_id TEXT NOT NULL CHECK(length(store_id)=32),
    last_change INTEGER NOT NULL DEFAULT 0 CHECK(last_change>=0),
    pruned_through INTEGER NOT NULL DEFAULT 0 CHECK(pruned_through>=0)
);
CREATE TABLE memory_changes (
    memory_id TEXT PRIMARY KEY NOT NULL,
    change INTEGER NOT NULL,
    removed_at TEXT
) WITHOUT ROWID;
CREATE INDEX memory_changes_by_change ON memory_changes(change);
CREATE TRIGGER memory_change_recorded AFTER INSERT ON memories BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
CREATE TRIGGER memory_change_updated AFTER UPDATE OF memory_type,category,context,title,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by) IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT NEW.id,last_change,NULL FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
CREATE TRIGGER memory_change_forgotten AFTER DELETE ON memories BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
    INSERT INTO memory_changes(memory_id,change,removed_at) SELECT OLD.id,last_change,CURRENT_TIMESTAMP FROM store_changes WHERE id=1 ON CONFLICT(memory_id) DO UPDATE SET change=excluded.change,removed_at=excluded.removed_at;
END;
CREATE TRIGGER link_change_added AFTER INSERT ON conversation_projects BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
END;
CREATE TRIGGER link_change_removed AFTER DELETE ON conversation_projects BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
END;
CREATE TRIGGER link_change_moved AFTER UPDATE OF origin,project ON conversation_projects
WHEN (OLD.origin,OLD.project) IS NOT (NEW.origin,NEW.project) BEGIN
    UPDATE store_changes SET last_change=last_change+1 WHERE id=1;
END;
INSERT INTO store_changes(id,store_id) VALUES (1,lower(hex(randomblob(16))));",
    )?;
    Ok(())
}

/// Version 9 indexes each memory by passage: the keyword index gains its
/// anchors and each passage's place, and numbers a memory's rows from its
/// key, so the triggers delete a range. The old index goes with its stamp,
/// and the rebuild that ends every upgrade ([`run`]) fills the new one, so
/// an upgrade through versions 8 and 9 rebuilds it once. The SQL is written
/// out as it was at version 9.
fn to_v9(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "DROP TABLE search_words;
CREATE VIRTUAL TABLE search_words USING fts5(category,title,type,body,anchors,start UNINDEXED,length UNINDEXED,detail=column,tokenize='ascii');
DELETE FROM search_state;
DROP TRIGGER search_inserted;
CREATE TRIGGER search_inserted AFTER INSERT ON memories BEGIN
    DELETE FROM search_words WHERE rowid BETWEEN (SELECT key*256 FROM search_keys WHERE id=NEW.id) AND (SELECT key*256+255 FROM search_keys WHERE id=NEW.id);
    DELETE FROM search_pending WHERE key IN (SELECT key FROM search_keys WHERE id=NEW.id);
    DELETE FROM search_keys WHERE id=NEW.id;
    INSERT INTO search_keys(id,memory_type,category,scope,project,source,status,updated_at) VALUES (NEW.id,NEW.memory_type,NEW.category,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.updated_at);
    INSERT INTO search_pending(key) SELECT key FROM search_keys WHERE id=NEW.id;
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
DROP TRIGGER search_deleted;
CREATE TRIGGER search_deleted AFTER DELETE ON memories BEGIN
    DELETE FROM search_words WHERE rowid BETWEEN (SELECT key*256 FROM search_keys WHERE id=OLD.id) AND (SELECT key*256+255 FROM search_keys WHERE id=OLD.id);
    DELETE FROM search_pending WHERE key IN (SELECT key FROM search_keys WHERE id=OLD.id);
    DELETE FROM search_keys WHERE id=OLD.id;
    DELETE FROM memory_vectors WHERE id=OLD.id;
    INSERT INTO search_changes(id) VALUES (OLD.id);
END;",
    )?;
    Ok(())
}

/// Version 8 gives the keyword index stored columns, so FTS5's
/// `secure-delete` takes a deleted entry's words out at once and a write
/// that removes text no longer merges the whole index. The old index goes,
/// with every word deleted under it, and so does its stamp: the rebuild
/// that ends every upgrade ([`run`]) fills the new one and sets
/// `secure-delete`. The SQL is written out as it was at version 8.
fn to_v8(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "DROP TABLE search_words;
CREATE VIRTUAL TABLE search_words USING fts5(category,title,type,body,detail=column,tokenize='ascii');
DELETE FROM search_state;",
    )?;
    Ok(())
}

/// Version 7 adds each memory's history: the events table, the writer row
/// and the triggers that fill them. History starts empty; no memory
/// changes. The SQL is written out as it was at version 7.
fn to_v7(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE memory_events (
    seq INTEGER PRIMARY KEY,
    memory_id TEXT NOT NULL,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    last_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    count INTEGER NOT NULL DEFAULT 1 CHECK(count >= 1),
    op TEXT NOT NULL CHECK(op IN ('record','confirm','update','supersede','merge','forget','import','revive','distinct','stale','move','origin_removed')),
    origin TEXT NOT NULL DEFAULT '',
    client TEXT NOT NULL DEFAULT '',
    before TEXT CHECK(before IS NULL OR json_valid(before)),
    imported TEXT
);
CREATE INDEX memory_events_by_memory ON memory_events(memory_id, seq);
CREATE TABLE memory_writer (
    id INTEGER PRIMARY KEY CHECK(id=1),
    client TEXT NOT NULL DEFAULT '',
    op TEXT,
    subject TEXT,
    origin TEXT NOT NULL DEFAULT ''
);
CREATE TRIGGER memory_event_recorded AFTER INSERT ON memories BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    VALUES (NEW.id,
        CASE (SELECT op FROM memory_writer WHERE id=1) WHEN 'merge' THEN 'merge' WHEN 'import' THEN 'import' ELSE 'record' END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_changed AFTER UPDATE ON memories BEGIN
    UPDATE memory_events SET last_at=CURRENT_TIMESTAMP,count=count+1,
        origin=coalesce(nullif((SELECT origin FROM memory_writer WHERE id=1),''),origin),
        client=coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL
    AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import')
    AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
        IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by)
    AND (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id));
    INSERT INTO memory_events(memory_id,op,origin,client,before)
    SELECT NEW.id,
        CASE
            WHEN (SELECT op FROM memory_writer WHERE id=1)='import' THEN 'import'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by) THEN 'confirm'
            WHEN NEW.status='stale' AND (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.evidence,NEW.evidence_ids,NEW.superseded_by) THEN 'stale'
            WHEN NEW.status='superseded' AND OLD.status IS NOT 'superseded' THEN 'supersede'
            WHEN OLD.status='superseded' AND NEW.status IS NOT 'superseded' THEN 'revive'
            WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
                IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by)
                AND NOT EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='update' AND subject=NEW.id) THEN 'move'
            ELSE 'update'
        END,
        coalesce((SELECT origin FROM memory_writer WHERE id=1),''),
        coalesce((SELECT client FROM memory_writer WHERE id=1),''),
        CASE WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
            IS (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by) THEN NULL
        ELSE json_remove(json_object(
            'type',OLD.memory_type,'category',OLD.category,'context',OLD.context,'title',OLD.title,
            'content',OLD.content,'reason',OLD.reason,'scope',OLD.scope,'project',OLD.project,
            'source',OLD.source,'status',OLD.status,'evidence',OLD.evidence,
            'evidence_ids',CASE WHEN json_valid(OLD.evidence_ids) THEN json(OLD.evidence_ids) ELSE OLD.evidence_ids END,
            'superseded_by',OLD.superseded_by),
            CASE WHEN OLD.memory_type IS NEW.memory_type THEN '$.type' ELSE '$._' END,
            CASE WHEN OLD.category IS NEW.category THEN '$.category' ELSE '$._' END,
            CASE WHEN OLD.context IS NEW.context THEN '$.context' ELSE '$._' END,
            CASE WHEN OLD.title IS NEW.title THEN '$.title' ELSE '$._' END,
            CASE WHEN OLD.content IS NEW.content THEN '$.content' ELSE '$._' END,
            CASE WHEN OLD.reason IS NEW.reason THEN '$.reason' ELSE '$._' END,
            CASE WHEN OLD.scope IS NEW.scope THEN '$.scope' ELSE '$._' END,
            CASE WHEN OLD.project IS NEW.project THEN '$.project' ELSE '$._' END,
            CASE WHEN OLD.source IS NEW.source THEN '$.source' ELSE '$._' END,
            CASE WHEN OLD.status IS NEW.status THEN '$.status' ELSE '$._' END,
            CASE WHEN OLD.evidence IS NEW.evidence THEN '$.evidence' ELSE '$._' END,
            CASE WHEN OLD.evidence_ids IS NEW.evidence_ids THEN '$.evidence_ids' ELSE '$._' END,
            CASE WHEN OLD.superseded_by IS NEW.superseded_by THEN '$.superseded_by' ELSE '$._' END)
        END
    WHERE (OLD.memory_type,OLD.category,OLD.context,OLD.title,OLD.content,OLD.reason,OLD.scope,OLD.project,OLD.source,OLD.status,OLD.evidence,OLD.evidence_ids,OLD.superseded_by)
        IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.title,NEW.content,NEW.reason,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.evidence,NEW.evidence_ids,NEW.superseded_by)
    OR (OLD.last_confirmed_at IS NOT NEW.last_confirmed_at AND EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op='import'))
    OR ((OLD.last_confirmed_at IS NOT NEW.last_confirmed_at OR EXISTS (SELECT 1 FROM memory_writer WHERE id=1 AND op IN ('update','confirm') AND subject=NEW.id))
        AND NOT EXISTS (SELECT 1 FROM memory_events WHERE seq=(SELECT max(seq) FROM memory_events WHERE memory_id=NEW.id) AND op='confirm' AND imported IS NULL));
END;
CREATE TRIGGER memory_event_forgotten AFTER DELETE ON memories BEGIN
    UPDATE memory_events SET origin='',client='',before=NULL,imported=NULL WHERE memory_id=OLD.id;
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.id,'forget',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_origin_removed AFTER DELETE ON memory_origins
WHEN EXISTS (SELECT 1 FROM memories WHERE id=OLD.memory_id) BEGIN
    INSERT INTO memory_events(memory_id,op,client) VALUES (OLD.memory_id,'origin_removed',coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;
CREATE TRIGGER memory_event_distinct AFTER INSERT ON memory_distinct BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    SELECT value,'distinct',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),'')
    FROM (SELECT NEW.a AS value UNION ALL SELECT NEW.b);
END;",
    )?;
    Ok(())
}

/// Version 5 adds the table of computed embedding cutoffs, empty until a
/// model without built-in cutoffs is calibrated; no memory changes. The SQL
/// is written out as it was at version 5.
fn to_v5(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE embedding_cutoffs (
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 200),
    length INTEGER NOT NULL CHECK(length > 0),
    duplicate REAL,
    related REAL,
    calibrated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY(model, length),
    CHECK((duplicate IS NULL) = (related IS NULL)),
    CHECK(duplicate IS NULL OR (related < duplicate AND duplicate <= 1.0 AND related >= -1.0))
);",
    )?;
    Ok(())
}

/// Version 6 replaces the FTS5 copy of every memory's text, which search
/// stopped reading when it began stemming words, with a keyword index of
/// each memory's stems, and queues every memory for it; no memory or vector
/// changes. The SQL is written out as it was at version 6. The index is
/// left unstamped: the rebuild that ends every upgrade ([`run`]) fills it
/// once, with the index SQL of the version the upgrade ends at.
fn to_v6(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER memory_search_inserted;
DROP TRIGGER memory_search_changed;
DROP TRIGGER memory_search_deleted;
DROP TABLE memory_search;
CREATE TABLE search_keys (
    key INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    memory_type TEXT NOT NULL,
    category TEXT NOT NULL,
    scope TEXT NOT NULL,
    project TEXT NOT NULL,
    source TEXT NOT NULL,
    status TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE VIRTUAL TABLE search_words USING fts5(category,title,type,body,content='',contentless_delete=1,detail=column,tokenize='ascii');
CREATE TABLE search_pending (key INTEGER PRIMARY KEY NOT NULL);
CREATE TABLE search_state (
    id INTEGER PRIMARY KEY CHECK(id=1),
    stemmed_by TEXT NOT NULL
);
CREATE TABLE search_changes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL
);
CREATE TRIGGER search_inserted AFTER INSERT ON memories BEGIN
    DELETE FROM search_words WHERE rowid IN (SELECT key FROM search_keys WHERE id=NEW.id);
    DELETE FROM search_pending WHERE key IN (SELECT key FROM search_keys WHERE id=NEW.id);
    DELETE FROM search_keys WHERE id=NEW.id;
    INSERT INTO search_keys(id,memory_type,category,scope,project,source,status,updated_at) VALUES (NEW.id,NEW.memory_type,NEW.category,NEW.scope,NEW.project,NEW.source,NEW.status,NEW.updated_at);
    INSERT INTO search_pending(key) SELECT key FROM search_keys WHERE id=NEW.id;
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
CREATE TRIGGER search_changed AFTER UPDATE ON memories BEGIN
    UPDATE search_keys SET id=NEW.id,memory_type=NEW.memory_type,category=NEW.category,scope=NEW.scope,project=NEW.project,source=NEW.source,status=NEW.status,updated_at=NEW.updated_at WHERE id=OLD.id;
    INSERT OR IGNORE INTO search_pending(key) SELECT key FROM search_keys WHERE id=NEW.id AND (NEW.memory_type IS NOT OLD.memory_type OR NEW.category IS NOT OLD.category OR NEW.title IS NOT OLD.title OR NEW.content IS NOT OLD.content OR NEW.context IS NOT OLD.context OR NEW.reason IS NOT OLD.reason OR NEW.evidence IS NOT OLD.evidence);
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
CREATE TRIGGER search_deleted AFTER DELETE ON memories BEGIN
    DELETE FROM search_words WHERE rowid IN (SELECT key FROM search_keys WHERE id=OLD.id);
    DELETE FROM search_pending WHERE key IN (SELECT key FROM search_keys WHERE id=OLD.id);
    DELETE FROM search_keys WHERE id=OLD.id;
    DELETE FROM memory_vectors WHERE id=OLD.id;
    INSERT INTO search_changes(id) VALUES (OLD.id);
END;
CREATE TRIGGER search_vector_inserted AFTER INSERT ON memory_vectors BEGIN
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
CREATE TRIGGER search_vector_changed AFTER UPDATE ON memory_vectors BEGIN
    INSERT INTO search_changes(id) VALUES (NEW.id);
END;
CREATE TRIGGER search_vector_deleted AFTER DELETE ON memory_vectors BEGIN
    INSERT INTO search_changes(id) VALUES (OLD.id);
END;
INSERT INTO search_keys(id,memory_type,category,scope,project,source,status,updated_at) SELECT id,memory_type,category,scope,project,source,status,updated_at FROM memories ORDER BY rowid;
INSERT INTO search_pending(key) SELECT key FROM search_keys;",
    )?;
    Ok(())
}

/// A step that needs nothing from the user.
fn always(_: &Connection, _: Option<&Titles>) -> Result<()> {
    Ok(())
}

/// Version 4 adds the table of conversations' linked projects; no memory
/// changes.
/// Version 4 adds conversation links, and stales a pattern whose support
/// moves only when the support ends up in a project the pattern is not in:
/// a whole project moving together keeps its patterns.
fn to_v4(conn: &Connection, _: Option<&Titles>) -> Result<()> {
    conn.execute_batch(schema::LINKS)?;
    conn.execute_batch(V4_TRIGGERS)?;
    Ok(())
}

/// The support triggers as they stand at schema version 4.
const V4_TRIGGERS: &str = "DROP TRIGGER memory_support_changed;
CREATE TRIGGER memory_support_changed AFTER UPDATE OF memory_type,category,context,content,source,status,evidence ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.content)
    IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.content)
    OR (OLD.source IS NOT NEW.source AND NOT (OLD.source='observed' AND NEW.source='explicit'))
    OR (OLD.status IS NOT NEW.status AND NOT (OLD.status='tentative' AND NEW.status='confirmed'))
    OR (OLD.evidence IS NOT NEW.evidence AND NOT (OLD.source='observed' AND NEW.source='explicit' AND NEW.evidence='')) BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=OLD.id);
END;
CREATE TRIGGER memory_support_moved AFTER UPDATE OF scope,project ON memories
WHEN (OLD.scope,OLD.project) IS NOT (NEW.scope,NEW.project) AND NOT (NEW.scope='global' AND NEW.project='') BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=OLD.id)
    AND (scope!='project' OR project IS NOT NEW.project);
END;";

/// Version 3 gives each memory a title: the map's, for every memory, or
/// a refusal listing what is missing.
fn titled(conn: &Connection, titles: Option<&Titles>) -> Result<BTreeMap<String, String>> {
    let memories = conn
        .prepare("SELECT id, content FROM memories ORDER BY rowid")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    titles::assign(
        &memories,
        titles,
        "Migrating to schema version 3",
        "`user-memory migrate --titles FILE` (`-` for stdin)",
    )
}

fn v3_titles(conn: &Connection, titles: Option<&Titles>) -> Result<()> {
    titled(conn, titles).map(drop)
}

/// Version 3 adds `memories.title`, a single line of at most 120 characters
/// listed in the index, taken from the titles map. A `CHECK` on a new column
/// needs the table rebuilt, so this step creates the version 3 table, copies
/// every row with its rowid (recall breaks ties by insertion order) and its
/// title, and swaps it in. The search index gains a title column and is
/// rebuilt from the table; stored vectors embed the same text as before and
/// stay. The SQL is written out as it was at version 3 so later schema changes
/// never alter what this step does.
fn to_v3(conn: &Connection, titles: Option<&Titles>) -> Result<()> {
    let titles = titled(conn, titles)?;
    conn.execute_batch(
        "DROP TRIGGER memory_origin_removed;
         CREATE TEMP TABLE step_titles (id TEXT PRIMARY KEY, title TEXT NOT NULL);",
    )?;
    let mut insert = conn.prepare("INSERT INTO temp.step_titles (id, title) VALUES (?1, ?2)")?;
    for (id, title) in &titles {
        insert.execute([id, title])?;
    }
    conn.execute_batch(V3_REBUILD)?;
    Ok(())
}

/// Everything after the titles are in `temp.step_titles`, as it stood at
/// schema version 3.
const V3_REBUILD: &str = "CREATE TABLE memories_v3 (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(id)=36 AND substr(id,9,1)='-' AND substr(id,14,1)='-' AND substr(id,19,1)='-' AND substr(id,24,1)='-' AND substr(id,15,1)='4' AND substr(id,20,1) IN ('8','9','a','b') AND length(replace(id,'-',''))=32 AND replace(id,'-','') NOT GLOB '*[^0-9a-f]*'),
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    memory_type TEXT NOT NULL,
    category TEXT NOT NULL,
    context TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL CHECK(length(title) BETWEEN 1 AND 120 AND instr(title,char(10))=0 AND instr(title,char(13))=0),
    content TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    scope TEXT NOT NULL DEFAULT 'global',
    project TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT 'explicit',
    status TEXT NOT NULL DEFAULT 'confirmed',
    evidence TEXT NOT NULL DEFAULT '',
    evidence_ids TEXT NOT NULL DEFAULT '[]',
    superseded_by TEXT,
    last_confirmed_at TEXT,
    CHECK(source='inferred' OR evidence_ids='[]'),
    CHECK(status IN ('confirmed','tentative','stale','superseded')),
    CHECK((status='superseded')=(superseded_by IS NOT NULL))
);
INSERT INTO memories_v3 (rowid,id,created_at,updated_at,memory_type,category,context,title,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,last_confirmed_at)
    SELECT m.rowid,m.id,m.created_at,m.updated_at,m.memory_type,m.category,m.context,d.title,m.content,m.reason,m.scope,m.project,m.source,m.status,m.evidence,m.evidence_ids,m.superseded_by,m.last_confirmed_at
    FROM memories m JOIN temp.step_titles d ON d.id=m.id ORDER BY m.rowid;
DROP TABLE temp.step_titles;
DROP TABLE memories;
ALTER TABLE memories_v3 RENAME TO memories;
CREATE TRIGGER memory_support_deleted AFTER DELETE ON memories BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=OLD.id);
END;
CREATE TRIGGER memory_support_changed AFTER UPDATE OF memory_type,category,context,content,scope,project,source,status,evidence ON memories
WHEN (OLD.memory_type,OLD.category,OLD.context,OLD.content,OLD.scope,OLD.project)
    IS NOT (NEW.memory_type,NEW.category,NEW.context,NEW.content,NEW.scope,NEW.project)
    OR (OLD.source IS NOT NEW.source AND NOT (OLD.source='observed' AND NEW.source='explicit'))
    OR (OLD.status IS NOT NEW.status AND NOT (OLD.status='tentative' AND NEW.status='confirmed'))
    OR (OLD.evidence IS NOT NEW.evidence AND NOT (OLD.source='observed' AND NEW.source='explicit' AND NEW.evidence='')) BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=OLD.id);
END;
CREATE TRIGGER memory_origin_removed AFTER DELETE ON memory_origins BEGIN
    UPDATE memories SET status='stale',updated_at=CURRENT_TIMESTAMP
    WHERE status!='superseded' AND EXISTS (SELECT 1 FROM json_each(evidence_ids) WHERE value=OLD.memory_id)
    AND (SELECT COUNT(DISTINCT o.origin) FROM json_each(memories.evidence_ids) e JOIN memory_origins o ON o.memory_id=e.value)
        + (SELECT COUNT(*) FROM json_each(memories.evidence_ids) e WHERE NOT EXISTS (SELECT 1 FROM memory_origins o WHERE o.memory_id=e.value)) < 2;
END;
DROP TABLE memory_search;
CREATE VIRTUAL TABLE memory_search USING fts5(id UNINDEXED,memory_type,category,title,content,context,reason,evidence,tokenize='unicode61 remove_diacritics 0');
INSERT INTO memory_search(id,memory_type,category,title,content,context,reason,evidence) SELECT id,memory_type,category,title,content,context,reason,evidence FROM memories;
CREATE TRIGGER memory_search_inserted AFTER INSERT ON memories BEGIN
    INSERT INTO memory_search(id,memory_type,category,title,content,context,reason,evidence) VALUES (NEW.id,NEW.memory_type,NEW.category,NEW.title,NEW.content,NEW.context,NEW.reason,NEW.evidence);
END;
CREATE TRIGGER memory_search_changed AFTER UPDATE OF memory_type,category,title,content,context,reason,evidence ON memories BEGIN
    UPDATE memory_search SET memory_type=NEW.memory_type,category=NEW.category,title=NEW.title,content=NEW.content,context=NEW.context,reason=NEW.reason,evidence=NEW.evidence WHERE id=OLD.id;
END;
CREATE TRIGGER memory_search_deleted AFTER DELETE ON memories BEGIN
    DELETE FROM memory_search WHERE id=OLD.id;
    DELETE FROM memory_vectors WHERE id=OLD.id;
END;";

const _: () = assert!(
    BASELINE + STEPS.len() as i64 == SCHEMA_VERSION,
    "every schema version after BASELINE needs a migration step"
);

/// What `migrate` found or did.
#[derive(Debug, PartialEq, Eq)]
pub enum Migration {
    /// The database has no tables yet; connecting creates the schema.
    Empty,
    /// Already at this version's schema.
    Current(i64),
    Migrated {
        from: i64,
        to: i64,
        backup: PathBuf,
    },
    /// A check found the store ready to migrate, and changed nothing.
    Ready {
        from: i64,
        to: i64,
    },
}

/// Whether a run migrates the store or only checks that it could.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Apply,
    Check,
}

impl Migration {
    /// What happened to the store at `db`, for the user.
    pub fn describe(&self, db: &Path) -> String {
        let db = db.display();
        match self {
            Self::Empty => format!("{db} holds no memory store yet; setup creates it."),
            Self::Current(version) => format!("{db} is up to date (schema version {version})."),
            Self::Migrated { from, to, backup } => format!(
                "Backed up {db} to {}\nMigrated {db} from schema version {from} to {to}.",
                backup.display()
            ),
            Self::Ready { from, to } => format!(
                "{db} can be migrated from schema version {from} to {to}; the check changed nothing."
            ),
        }
    }

    /// Why a titles map the user gave was not used, so it is never ignored
    /// silently; `None` when a migration step read it.
    pub fn unused_titles(&self) -> Option<String> {
        match self {
            Self::Empty => Some("No titles map was needed: there is no store to migrate.".into()),
            Self::Current(version) => Some(format!(
                "No titles map was needed: the store is already at schema version {version}."
            )),
            Self::Migrated { from, .. } | Self::Ready { from, .. } if *from >= TITLED_VERSION => {
                Some(format!(
                    "No titles map was needed: the store was already at schema version {from}."
                ))
            }
            Self::Migrated { .. } | Self::Ready { .. } => None,
        }
    }
}

/// The first schema version whose memories carry titles.
const TITLED_VERSION: i64 = 3;

/// Upgrades the store at `db` to this version's schema, after writing a
/// backup beside it. The step to version 3 takes each memory's title from
/// `titles`.
pub fn migrate(db: &Path, titles: Option<&Titles>) -> Result<Migration> {
    run(db, BASELINE, STEPS, titles, Mode::Apply)
}

/// Checks that the store at `db` could be migrated with `titles`, refusing
/// as `migrate` would, without changing or backing up anything: an upgrade
/// can learn what it needs before it stops a running server.
pub fn check_migration(db: &Path, titles: Option<&Titles>) -> Result<Migration> {
    run(db, BASELINE, STEPS, titles, Mode::Check)
}

fn run(
    db: &Path,
    baseline: i64,
    steps: &[Step],
    titles: Option<&Titles>,
    mode: Mode,
) -> Result<Migration> {
    let current = baseline + steps.len() as i64;
    if !db.is_file() {
        bail!(
            "No memory store at {}; run setup to create one",
            db.display()
        );
    }
    let flags = match mode {
        Mode::Apply => OpenFlags::SQLITE_OPEN_READ_WRITE,
        Mode::Check => OpenFlags::SQLITE_OPEN_READ_ONLY,
    };
    let mut conn = Connection::open_with_flags(db, flags)
        .with_context(|| format!("Cannot open {}", db.display()))?;
    conn.busy_timeout(super::schema::BUSY)?;
    // Off for the whole run, as SQLite prescribes for schema changes: with
    // them on, rebuilding a table would cascade-delete every conversation
    // and distinct pair that refers to it. The check before commit restores
    // the guarantee.
    conn.pragma_update(None, "foreign_keys", false)?;
    // As on every connection that writes (`schema::connect`): a dropped
    // table's pages, such as an old keyword index's, are zeroed, not left in
    // free space.
    conn.pragma_update(None, "secure_delete", true)?;
    // Decide and migrate under one write lock: no other writer can slip in
    // between the backup and the migration, or between steps. A check only
    // reads, so a running server keeps writing.
    let behavior = match mode {
        Mode::Apply => TransactionBehavior::Immediate,
        Mode::Check => TransactionBehavior::Deferred,
    };
    // The store's write turn too, as every write takes it, so the marker of
    // its changes is rewritten before another writer's.
    let turn = match mode {
        Mode::Apply => Some(schema::store_turn(db)?),
        Mode::Check => None,
    };
    let tx = conn.transaction_with_behavior(behavior)?;
    let from = schema::version(&tx)?;
    let kind = schema::inspect(&tx, from, baseline, current)?;
    match kind {
        Found::Empty => return Ok(Migration::Empty),
        Found::Current => {
            if let Some(turn) = &turn {
                // A marker that does not match the store renews its id, as
                // at any write, before the marker is written for it.
                turn.begin(&tx)?;
                // A binary that stems words differently rebuilds the keyword
                // index here, where setup and the installers upgrade the
                // store. A commit that changed nothing writes nothing.
                super::index::refresh(&tx)?;
                tx.commit()?;
                turn.publish(&conn);
            }
            return Ok(Migration::Current(from));
        }
        Found::Older => {}
        Found::Newer | Found::Foreign => {
            bail!(schema::refusal(&tx, db, from, &kind, current)?.unwrap_or_default())
        }
    }
    // A damaged store is never migrated, nor backed up for it: the steps
    // copy its rows, and a damaged index can hide some of them.
    let found = problems(&tx)?;
    if !found.is_empty() {
        bail!(
            "{} is damaged, so it was not migrated and nothing changed; run `user-memory repair` first, then migrate again:\n  {}",
            db.display(),
            found.join("\n  ")
        );
    }
    for version in from..current {
        (steps[(version - baseline) as usize].check)(&tx, titles)?;
    }
    if mode == Mode::Check {
        return Ok(Migration::Ready { from, to: current });
    }
    let stamp: String =
        tx.query_row("SELECT strftime('%Y%m%dT%H%M%SZ','now')", [], |r| r.get(0))?;
    let backup = write_backup(
        db,
        &stamp,
        beside(db, &format!("v{from}"))?,
        "migrated",
        memory_rows(&tx)?,
    )?;
    let migrated = (|| -> Result<()> {
        for version in from..current {
            (steps[(version - baseline) as usize].apply)(&tx, titles).with_context(|| {
                format!("Migrating schema version {version} to {}", version + 1)
            })?;
            tx.pragma_update(None, "user_version", version + 1)?;
        }
        // A step that changes the keyword index leaves it to be built here,
        // once, with this binary's code, however many steps changed it.
        super::index::refresh(&tx)?;
        // A migrated store is read whole once by every session.
        super::changes::renew(&tx)?;
        let violations: i64 =
            tx.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })?;
        if violations > 0 {
            bail!("Migration left {violations} rows referring to missing memories");
        }
        Ok(())
    })();
    match migrated {
        Ok(()) => {
            tx.commit()?;
            if let Some(turn) = &turn {
                turn.publish(&conn);
            }
            // Built for the store before, so of no use to it now.
            super::delivery_files::drop_store(db);
        }
        Err(err) => {
            drop(tx);
            return Err(err.context(format!(
                "Migration rolled back: {} is unchanged; a backup is at {}",
                db.display(),
                backup.display()
            )));
        }
    }
    Ok(Migration::Migrated {
        from,
        to: current,
        backup,
    })
}

/// Names `<store>.<LABEL>-<UTC time>.bak` beside the store, for
/// `write_backup`: `v<FROM>` for a migration, `repair` for a repair, `move`
/// for a project move. Never rotated, unlike the automatic backups in
/// `backups/`.
pub(crate) fn beside(db: &Path, label: &str) -> Result<impl Fn(&str) -> PathBuf> {
    let name = db
        .file_name()
        .context("Invalid memory store path")?
        .to_string_lossy()
        .into_owned();
    let label = label.to_owned();
    Ok(move |stamp: &str| db.with_file_name(format!("{name}.{label}-{stamp}.bak")))
}

/// The names a backup tries within one second, `<time>` then `<time>-2` up
/// to this: a second holds a few backups at most, such as a migration
/// rolled back and run again, so finding them all taken means something
/// else is creating files under these names.
const BACKUP_NAMES: u32 = 100;

/// The memories in the table itself, counted without any index: a damaged
/// index can list more or fewer.
pub(crate) fn memory_rows(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM memories NOT INDEXED", [], |r| {
        r.get(0)
    })
}

/// Copies the store page by page into a new file, mode 0600, and returns
/// its path. `name` gives the path for the UTC time `stamp`; when an
/// earlier backup holds that name, as one from the same second does, the
/// next is tried: `<stamp>-2`, `<stamp>-3`. The file is created only where
/// none exists, in the same call that finds the name free, so two backups
/// never share a file. The copy is accepted only if it holds all
/// `memories`. A second connection takes the copy, so it sees exactly
/// what the caller's open write transaction is about to change. `task`
/// names that change, as in "nothing was migrated".
pub(crate) fn write_backup(
    db: &Path,
    stamp: &str,
    name: impl Fn(&str) -> PathBuf,
    task: &str,
    memories: i64,
) -> Result<PathBuf> {
    let mut again = 1;
    let backup = loop {
        let backup = if again == 1 {
            name(stamp)
        } else {
            name(&format!("{stamp}-{again}"))
        };
        match create_private(&backup) {
            Ok(_) => break backup,
            Err(err) if err.kind() == ErrorKind::AlreadyExists && again < BACKUP_NAMES => {
                again += 1;
            }
            Err(err) => {
                return Err(anyhow::Error::new(err).context(format!(
                    "Cannot create the backup {}; nothing was {task}",
                    backup.display()
                )));
            }
        }
    };
    let copied = copy_into(db, &backup).and_then(|copied| {
        if copied != memories {
            bail!("the backup holds {copied} of the store's {memories} memories");
        }
        Ok(())
    });
    if let Err(err) = copied {
        let _ = fs::remove_file(&backup);
        return Err(err.context(format!(
            "Cannot back up {}; nothing was {task}",
            db.display()
        )));
    }
    Ok(backup)
}

/// Creates the empty file `path`, private, never replacing one.
pub(crate) fn create_private(path: &Path) -> std::io::Result<fs::File> {
    crate::private::create_file(fs::OpenOptions::new().write(true).create_new(true), path)
}

/// Copies the store page by page into the empty file `backup`, as one
/// file on disk, and returns the memories the copy holds. Page by page,
/// unlike `VACUUM INTO`, which copies rows and may read them through a
/// damaged index: the copy is the store exactly as it is, damage included,
/// and holds what its write-ahead log holds too.
pub(crate) fn copy_into(db: &Path, backup: &Path) -> Result<i64> {
    let source = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.busy_timeout(super::budget::wait(super::schema::BUSY))?;
    let mut copy = Connection::open(backup)?;
    let copying = Backup::new(&source, &mut copy)?;
    // A step waits for the store's lock as long as the source's busy
    // timeout. One that still finds it locked gives up: stepping again
    // would spin for as long as another program keeps the store locked.
    loop {
        match copying.step(COPY_PAGES)? {
            StepResult::Done => break,
            StepResult::More => {}
            _ => bail!(
                "database is locked: another connection kept the store locked while it was copied"
            ),
        }
    }
    drop(copying);
    // The copy takes the store's write-ahead log mode. The rollback
    // journal keeps the backup one whole file, with no -wal or -shm
    // beside it, so copying it back restores everything.
    copy.pragma_update_and_check(None, "journal_mode", "DELETE", |r| r.get::<_, String>(0))?;
    drop(copy);
    drop(source);
    // Opened for writing: Windows syncs only a handle that may write
    // (FlushFileBuffers needs write access) and refuses a read-only one.
    fs::OpenOptions::new()
        .write(true)
        .open(backup)?
        .sync_all()?;
    Ok(memory_rows(&Connection::open_with_flags(
        backup,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// A store holding one memory, stamped as version 2 of the fake chains
    /// below whatever the real schema version is.
    fn store(dir: &Path) -> PathBuf {
        let db = dir.join("memories.sqlite3");
        let conn = schema::connect(&db).unwrap();
        conn.execute(
            "INSERT INTO memories (id,memory_type,category,title,content) VALUES ('e0000001-0000-4000-8000-000000000001','preference','programming','Prefer Rust','Prefer Rust')",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        db
    }

    fn ready(_: &Connection, _: Option<&Titles>) -> Result<()> {
        Ok(())
    }

    /// A step that is always ready to run.
    fn step(apply: fn(&Connection, Option<&Titles>) -> Result<()>) -> Step {
        Step {
            check: ready,
            apply,
        }
    }

    fn refusing(_: &Connection, _: Option<&Titles>) -> Result<()> {
        bail!("needs titles")
    }

    #[test]
    fn a_check_runs_the_step_checks_and_changes_nothing() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let before = fs::read(&db).unwrap();
        let ready = run(&db, 2, &[step(first), step(second)], None, Mode::Check).unwrap();
        assert_eq!(ready, Migration::Ready { from: 2, to: 4 });
        let steps = [
            step(first),
            Step {
                check: refusing,
                apply: second,
            },
        ];
        let err = run(&db, 2, &steps, None, Mode::Check).unwrap_err();
        assert_eq!(err.to_string(), "needs titles");
        assert_eq!(fs::read(&db).unwrap(), before);
        assert!(backups(tmp.path()).is_empty());
        assert_eq!(
            ready.describe(Path::new("m.sqlite3")),
            "m.sqlite3 can be migrated from schema version 2 to 4; the check changed nothing."
        );
        assert_eq!(ready.unused_titles(), None);
        assert!(
            Migration::Ready { from: 3, to: 4 }
                .unused_titles()
                .is_some()
        );
    }

    #[test]
    fn a_titles_map_is_reported_unless_the_step_to_version_3_read_it() {
        let migrated = |from| Migration::Migrated {
            from,
            to: 4,
            backup: PathBuf::from("m.bak"),
        };
        assert_eq!(migrated(2).unused_titles(), None);
        assert_eq!(
            migrated(3).unused_titles().as_deref(),
            Some("No titles map was needed: the store was already at schema version 3.")
        );
        assert_eq!(
            Migration::Current(3).unused_titles().as_deref(),
            Some("No titles map was needed: the store is already at schema version 3.")
        );
        assert_eq!(
            Migration::Empty.unused_titles().as_deref(),
            Some("No titles map was needed: there is no store to migrate.")
        );
    }

    #[test]
    fn a_step_that_refuses_its_inputs_leaves_no_backup_and_no_change() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let before = fs::read(&db).unwrap();
        let steps = [
            step(first),
            Step {
                check: refusing,
                apply: second,
            },
        ];
        let err = run(&db, 2, &steps, None, Mode::Apply)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "needs titles");
        assert_eq!(fs::read(&db).unwrap(), before);
        assert!(backups(tmp.path()).is_empty());
    }

    fn backups(dir: &Path) -> Vec<PathBuf> {
        let mut found: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "bak"))
            .collect();
        found.sort();
        found
    }

    /// Notes which step ran, the version it saw, and whether a backup
    /// already existed beside the store when it ran.
    fn log(conn: &Connection, step: i64) -> Result<()> {
        let path: String = conn.query_row(
            "SELECT file FROM pragma_database_list WHERE name='main'",
            [],
            |r| r.get(0),
        )?;
        let dir = Path::new(&path).parent().unwrap();
        let backed_up = !backups(dir).is_empty();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS steps (step, seen, backed_up)")?;
        conn.execute(
            "INSERT INTO steps VALUES (?1, (SELECT user_version FROM pragma_user_version), ?2)",
            rusqlite::params![step, backed_up],
        )?;
        Ok(())
    }

    fn first(conn: &Connection, _: Option<&Titles>) -> Result<()> {
        log(conn, 1)?;
        conn.execute_batch("ALTER TABLE memories ADD COLUMN mood TEXT NOT NULL DEFAULT 'calm'")?;
        Ok(())
    }

    fn second(conn: &Connection, _: Option<&Titles>) -> Result<()> {
        log(conn, 2)
    }

    fn failing(conn: &Connection, _: Option<&Titles>) -> Result<()> {
        log(conn, 2)?;
        bail!("step two broke")
    }

    fn orphan(conn: &Connection, _: Option<&Titles>) -> Result<()> {
        conn.execute(
            "INSERT INTO memory_origins (memory_id, origin) VALUES ('e0000009-0000-4000-8000-000000000009','chat/x')",
            [],
        )?;
        Ok(())
    }

    /// Rebuilds the memories table the way SQLite documents for changes
    /// ALTER TABLE cannot make: triggers elsewhere that name the table are
    /// dropped first (a real step recreates them afterwards).
    fn rebuild(conn: &Connection, _: Option<&Titles>) -> Result<()> {
        conn.execute_batch(
            "DROP TRIGGER memory_origin_removed;
             DROP TRIGGER memory_event_origin_removed;
             DROP TRIGGER memory_support_ended;
             DROP TRIGGER memory_event_ended;
             DROP TRIGGER memory_event_reopened;
             DROP TRIGGER memory_change_reopened;
             DROP VIEW live_memories;
             DROP VIEW out_of_force;
             CREATE TABLE memories_new (id TEXT PRIMARY KEY NOT NULL, created_at, updated_at, memory_type, category, context, content, reason, scope, project, source, status, evidence, evidence_ids, superseded_by, last_confirmed_at);
             INSERT INTO memories_new SELECT id,created_at,updated_at,memory_type,category,context,content,reason,scope,project,source,status,evidence,evidence_ids,superseded_by,last_confirmed_at FROM memories;
             DROP TABLE memories;
             ALTER TABLE memories_new RENAME TO memories;",
        )?;
        Ok(())
    }

    #[test]
    fn rebuilding_a_table_keeps_the_rows_that_refer_to_it() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        Connection::open(&db)
            .unwrap()
            .execute(
                "INSERT INTO memory_origins (memory_id, origin) VALUES ('e0000001-0000-4000-8000-000000000001','chat/x')",
                [],
            )
            .unwrap();
        run(&db, 2, &[step(rebuild)], None, Mode::Apply).unwrap();
        let origins: i64 = Connection::open(&db)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM memory_origins", [], |r| r.get(0))
            .unwrap();
        assert_eq!(origins, 1, "the rebuild cascaded into conversations");
    }

    #[test]
    fn steps_run_in_order_after_a_backup_and_stamp_each_version() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let out = run(&db, 2, &[step(first), step(second)], None, Mode::Apply).unwrap();
        let backup = backups(tmp.path()).pop().expect("a backup");
        assert_eq!(
            out,
            Migration::Migrated {
                from: 2,
                to: 4,
                backup: backup.clone()
            }
        );
        let name = backup.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("memories.sqlite3.v2-"), "{name}");
        assert_eq!(
            name.len(),
            "memories.sqlite3.v2-20261015T120000Z.bak".len(),
            "{name}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let conn = Connection::open(&db).unwrap();
        assert_eq!(schema::version(&conn).unwrap(), 4);
        let steps: Vec<(i64, i64, bool)> = conn
            .prepare("SELECT step, seen, backed_up FROM steps ORDER BY rowid")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(steps, [(1, 2, true), (2, 3, true)]);
        let mood: String = conn
            .query_row("SELECT mood FROM memories", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mood, "calm");
        // The backup is the store as it was, still at version 2.
        let old = Connection::open(&backup).unwrap();
        assert_eq!(schema::version(&old).unwrap(), 2);
        let content: String = old
            .query_row("SELECT content FROM memories", [], |r| r.get(0))
            .unwrap();
        assert_eq!(content, "Prefer Rust");
        assert_eq!(
            run(&db, 2, &[step(first), step(second)], None, Mode::Apply).unwrap(),
            Migration::Current(4)
        );
        assert_eq!(
            backups(tmp.path()).len(),
            1,
            "nothing to migrate, no backup"
        );
    }

    #[test]
    fn a_failing_step_rolls_back_the_whole_run_and_keeps_the_backup() {
        for steps in [[step(first), step(failing)], [step(first), step(orphan)]] {
            let tmp = tempdir().unwrap();
            let db = store(tmp.path());
            let before = fs::read(&db).unwrap();
            let err = format!("{:#}", run(&db, 2, &steps, None, Mode::Apply).unwrap_err());
            assert!(err.contains("Migration rolled back"), "{err}");
            assert!(err.contains("is unchanged; a backup is at"), "{err}");
            assert_eq!(fs::read(&db).unwrap(), before, "{err}");
            assert_eq!(backups(tmp.path()).len(), 1);
        }
    }

    #[test]
    fn newer_foreign_and_missing_stores_are_refused_without_a_backup() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let conn = Connection::open(&db).unwrap();
        conn.pragma_update(None, "user_version", 5).unwrap();
        let err = run(&db, 2, &[step(first), step(second)], None, Mode::Apply)
            .unwrap_err()
            .to_string();
        assert!(err.contains("older than the store"), "{err}");
        conn.pragma_update(None, "user_version", 1).unwrap();
        let err = run(&db, 2, &[step(first), step(second)], None, Mode::Apply)
            .unwrap_err()
            .to_string();
        assert!(err.contains("has schema version 1 but"), "{err}");
        assert!(backups(tmp.path()).is_empty());
        let missing = tmp.path().join("missing.sqlite3");
        let err = run(&missing, 2, &[step(first)], None, Mode::Apply)
            .unwrap_err()
            .to_string();
        assert!(err.contains("run setup to create one"), "{err}");
        assert!(!missing.exists());
        let empty = tmp.path().join("empty.sqlite3");
        fs::write(&empty, "").unwrap();
        assert_eq!(
            run(&empty, 2, &[step(first)], None, Mode::Apply).unwrap(),
            Migration::Empty
        );
        assert_eq!(fs::read(&empty).unwrap(), b"");
    }

    #[test]
    fn a_damaged_store_is_repaired_before_it_is_migrated() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        // Part of the keyword index is lost; a backup copies it as it is.
        let conn = Connection::open(&db).unwrap();
        conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, false)
            .unwrap();
        conn.execute_batch("DELETE FROM search_words_data WHERE id > 1")
            .unwrap();
        drop(conn);
        let before = fs::read(&db).unwrap();
        let steps = [step(first), step(second)];
        for mode in [Mode::Check, Mode::Apply] {
            let err = format!("{:#}", run(&db, 2, &steps, None, mode).unwrap_err());
            assert!(
                err.contains("is damaged, so it was not migrated and nothing changed")
                    && err.contains("run `user-memory repair` first")
                    && err.contains("search_words"),
                "{err}"
            );
            assert_eq!(fs::read(&db).unwrap(), before);
            assert!(backups(tmp.path()).is_empty());
        }
        assert!(matches!(
            super::super::repair(&db).unwrap(),
            super::super::repair::Repair::Repaired { .. }
        ));
        assert!(matches!(
            run(&db, 2, &steps, None, Mode::Apply).unwrap(),
            Migration::Migrated { from: 2, to: 4, .. }
        ));
    }

    #[test]
    fn a_backup_never_replaces_an_existing_file() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        Connection::open(&db)
            .unwrap()
            .execute(
                "INSERT INTO memories (id,memory_type,category,title,content) VALUES ('e0000004-0000-4000-8000-000000000004','preference','writing','Answer briefly','Answer briefly')",
                [],
            )
            .unwrap();
        let at = |stamp: &str| tmp.path().join(format!("{stamp}.bak"));
        // Every name a second allows is taken: nothing is replaced.
        fs::write(at("taken"), "keep me").unwrap();
        for again in 2..=BACKUP_NAMES {
            fs::write(at(&format!("taken-{again}")), "keep me").unwrap();
        }
        let err = format!(
            "{:#}",
            write_backup(&db, "taken", at, "migrated", 2).unwrap_err()
        );
        assert!(
            err.contains(&format!("taken-{BACKUP_NAMES}.bak; nothing was migrated")),
            "{err}"
        );
        assert_eq!(fs::read(at("taken")).unwrap(), b"keep me");
        assert_eq!(
            fs::read(at(&format!("taken-{BACKUP_NAMES}"))).unwrap(),
            b"keep me"
        );
        let fresh = write_backup(&db, "fresh", at, "migrated", 2).unwrap();
        assert_eq!(fresh, at("fresh"));
        assert_eq!(memory_rows(&Connection::open(&fresh).unwrap()).unwrap(), 2);
        // A copy short of the store's memories is removed.
        let err = format!(
            "{:#}",
            write_backup(&db, "refused", at, "repaired", 3).unwrap_err()
        );
        assert!(
            err.contains("the backup holds 2 of the store's 3 memories")
                && err.contains("nothing was repaired"),
            "{err}"
        );
        assert!(!at("refused").exists());
        assert_eq!(
            beside(Path::new("/d/m.sqlite3"), "v2").unwrap()("20261015T120000Z"),
            Path::new("/d/m.sqlite3.v2-20261015T120000Z.bak")
        );
    }

    #[test]
    fn a_second_backup_in_the_same_second_gets_the_next_free_name() {
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let name = beside(&db, "v10").unwrap();
        let stamp = "20261116T120000Z";
        let first = write_backup(&db, stamp, &name, "migrated", 1).unwrap();
        let second = write_backup(&db, stamp, &name, "migrated", 1).unwrap();
        let third = write_backup(&db, stamp, &name, "migrated", 1).unwrap();
        let file = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(
            [file(&first), file(&second), file(&third)],
            [
                "memories.sqlite3.v10-20261116T120000Z.bak",
                "memories.sqlite3.v10-20261116T120000Z-2.bak",
                "memories.sqlite3.v10-20261116T120000Z-3.bak",
            ]
        );
        for backup in [&first, &second, &third] {
            assert_eq!(memory_rows(&Connection::open(backup).unwrap()).unwrap(), 1);
        }
    }

    #[test]
    fn versions_are_classified_against_the_baseline_and_this_binary() {
        use schema::{Found, classify};
        assert_eq!(classify(4, true, 2, 4), Found::Current);
        assert_eq!(classify(0, false, 2, 4), Found::Empty);
        assert_eq!(classify(0, true, 2, 4), Found::Foreign);
        assert_eq!(classify(1, true, 2, 4), Found::Foreign);
        assert_eq!(classify(2, true, 2, 4), Found::Older);
        assert_eq!(classify(3, true, 2, 4), Found::Older);
        assert_eq!(classify(5, true, 2, 4), Found::Newer);
        let tmp = tempdir().unwrap();
        let db = store(tmp.path());
        let conn = Connection::open(&db).unwrap();
        let message = |found| {
            let kind = schema::inspect(&conn, found, 2, 4).unwrap();
            schema::refusal(&conn, &db, found, &kind, 4).unwrap()
        };
        let older = message(3).unwrap();
        assert!(
            older.ends_with("has schema version 3; run the installer again (or ./setup, or `user-memory migrate`) to upgrade it to version 4. A backup is made first; the store was left unchanged."),
            "{older}"
        );
        let newer = message(5).unwrap();
        assert!(
            newer.contains("has schema version 5, but this user-memory is older than the store (it uses version 4); update user-memory and restart your client."),
            "{newer}"
        );
        assert_eq!(message(4), None);
    }
}
