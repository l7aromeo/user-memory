//! Review's groups for targets (#326): memories with no targets, for the
//! agent to propose some and the user to approve; targets that look too
//! narrow or too broad by what sessions did with the memory; and the
//! user's choice that a memory needs none.

use super::super::{
    Memory,
    applies_to::{self, AppliesTo},
    read::is_rule,
    target,
};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// The memories the user said need no targets, so review stops proposing
/// targets for them. A row goes when the memory is forgotten, by cascade,
/// and when its targets are set, by the trigger: the row means the user
/// chose none. Recording one is a `no_targets` event in the memory's
/// history. Part of the stored schema since version 18.
pub(in crate::memory) const TABLE: &str = "CREATE TABLE IF NOT EXISTS memory_no_targets (
    memory TEXT PRIMARY KEY NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS memory_no_targets_cleared AFTER UPDATE OF applies_to ON memories
WHEN NEW.applies_to != '[]' BEGIN
    DELETE FROM memory_no_targets WHERE memory=NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS memory_event_no_targets AFTER INSERT ON memory_no_targets BEGIN
    INSERT INTO memory_events(memory_id,op,origin,client)
    VALUES (NEW.memory,'no_targets',coalesce((SELECT origin FROM memory_writer WHERE id=1),''),coalesce((SELECT client FROM memory_writer WHERE id=1),''));
END;";

/// Sessions since a memory's targets were set in which it was read, and
/// never shown or held, before review calls its targets too narrow. Three,
/// as for a note's holds (`usage::HOLD_OVERRIDES`): an agent also reads
/// rules from the index at session start, for no step at all, so one or
/// two sessions can be chance, while three in the kept window are a
/// pattern. "Never" shown, since targets that reach a step even once reach
/// some of its uses.
pub(super) const NARROW_READS: usize = 3;

/// Sessions since a memory's targets were set in which it was shown or
/// held, and never read, before review calls its targets too broad. Ten, a
/// quarter of a project's kept sessions (`usage::USE_WINDOW`): a shown
/// passage is often enough on its own, so never opening the memory says
/// little until it happens in many sessions.
pub(super) const BROAD_SHOWN: usize = 10;

/// What a session did with a memory, counted by session.
#[derive(Default, Clone, Copy)]
pub(super) struct Use {
    /// Sessions in the kept window that read it, whenever its targets were set.
    read: usize,
    /// Sessions in the kept window that read it and were never shown it.
    missed: usize,
    /// Sessions in the kept window shown or held it.
    shown: usize,
    /// Since its targets, or anything else that starts its hold count
    /// again, last changed (`hold_reset.seq`): sessions that read it.
    read_since: usize,
    /// Since then: sessions shown or held it.
    shown_since: usize,
    /// Since then: sessions held it.
    held_since: usize,
    /// Since then: sessions that ran past its hold.
    overridden_since: usize,
}

/// Each memory's use, counted by session across the projects' kept
/// windows: one pass over `memory_use`, its rows grouped by memory and
/// session, with `hold_reset` telling which came after the memory last
/// changed what it asks or where it holds.
pub(super) fn uses(conn: &Connection) -> Result<HashMap<String, Use>> {
    let mut statement = conn.prepare(
        "SELECT memory, sum(r), sum(r AND NOT s), sum(s), sum(r AND after), sum(s AND after), sum(h AND after), sum(o AND after)
         FROM (SELECT u.memory AS memory, max(u.read) AS r, max(u.shown OR coalesce(u.held,0)) AS s,
                      max(coalesce(u.held,0)) AS h, max(coalesce(u.overridden,0)) AS o,
                      max(u.seq > coalesce(reset.seq,0)) AS after
               FROM memory_use u LEFT JOIN hold_reset reset ON reset.memory = u.memory
               GROUP BY u.memory, u.origin)
         GROUP BY memory",
    )?;
    let counts = statement.query_map([], |r| {
        let count = |i: usize| -> rusqlite::Result<usize> {
            Ok(usize::try_from(r.get::<_, i64>(i)?).unwrap_or_default())
        };
        Ok((
            r.get::<_, String>(0)?,
            Use {
                read: count(1)?,
                missed: count(2)?,
                shown: count(3)?,
                read_since: count(4)?,
                shown_since: count(5)?,
                held_since: count(6)?,
                overridden_since: count(7)?,
            },
        ))
    })?;
    Ok(counts.collect::<rusqlite::Result<_>>()?)
}

/// The memories the user said need no targets.
pub(super) fn declined(conn: &Connection) -> Result<HashSet<String>> {
    Ok(conn
        .prepare("SELECT memory FROM memory_no_targets")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// A group of the targets kinds: its members by index into the reviewed
/// memories, with each member's fields beyond the common ones.
pub(super) struct Listed {
    pub(super) members: Vec<usize>,
    pub(super) fields: HashMap<usize, Value>,
}

/// Memories in force with no targets that the user didn't decline, rules
/// first, then those most often read where no hook showed them, read most,
/// and newest. Patterns are left out: an inferred pattern is about
/// behaviour, not a step.
pub(super) fn untargeted(
    memories: &[Memory],
    in_force: &dyn Fn(usize) -> bool,
    uses: &HashMap<String, Use>,
    declined: &HashSet<String>,
) -> Listed {
    // Each candidate's use and whether it is a rule, looked up once rather
    // than in every comparison of the sort.
    let mut candidates: Vec<(usize, bool, Use)> = (0..memories.len())
        .filter_map(|i| {
            let m = &memories[i];
            let id = m.id.to_string();
            let listed = in_force(i)
                && m.applies_to.is_empty()
                && m.source != "inferred"
                && !declined.contains(&id);
            listed.then(|| {
                let rule = is_rule(&m.source, &m.status, &m.memory_type);
                (i, rule, uses.get(&id).copied().unwrap_or_default())
            })
        })
        .collect();
    candidates.sort_by(|(a, rule_a, used_a), (b, rule_b, used_b)| {
        rule_b
            .cmp(rule_a)
            .then_with(|| used_b.missed.cmp(&used_a.missed))
            .then_with(|| used_b.read.cmp(&used_a.read))
            .then_with(|| super::recency(&memories[*b]).cmp(&super::recency(&memories[*a])))
            .then_with(|| memories[*a].id.cmp(&memories[*b].id))
    });
    let members = candidates.iter().map(|(i, _, _)| *i).collect();
    // Spans are read only for the members a review lists; the rest are
    // counted in `left_out`.
    let fields = candidates
        .iter()
        .take(super::MAX_MEMBERS)
        .map(|(i, _, u)| {
            (
                *i,
                json!({"use":{"read":u.read,"shown":u.shown},"spans":spans(&memories[*i])}),
            )
        })
        .collect();
    Listed { members, fields }
}

/// Memories in force whose targets were read in at least [`NARROW_READS`]
/// sessions since they were set, and never shown or held: most reads first.
pub(super) fn narrow(
    memories: &[Memory],
    in_force: &dyn Fn(usize) -> bool,
    uses: &HashMap<String, Use>,
) -> Listed {
    outcome(memories, in_force, uses, |u| {
        (u.read_since >= NARROW_READS && u.shown_since == 0)
            .then(|| (u.read_since, json!({"read":u.read_since})))
    })
}

/// Memories in force whose targets were shown or held in at least
/// [`BROAD_SHOWN`] sessions since they were set, and never read: most
/// shown first, with how many of those sessions held a command and ran
/// past it.
pub(super) fn broad(
    memories: &[Memory],
    in_force: &dyn Fn(usize) -> bool,
    uses: &HashMap<String, Use>,
) -> Listed {
    outcome(memories, in_force, uses, |u| {
        (u.shown_since >= BROAD_SHOWN && u.read_since == 0).then(|| {
            (
                u.shown_since,
                json!({"shown":u.shown_since,"held":u.held_since,"overridden":u.overridden_since}),
            )
        })
    })
}

/// The memories in force with targets that `test` lists, by its count,
/// most first, then the smallest id; each with its targets and `use`.
fn outcome(
    memories: &[Memory],
    in_force: &dyn Fn(usize) -> bool,
    uses: &HashMap<String, Use>,
    test: impl Fn(&Use) -> Option<(usize, Value)>,
) -> Listed {
    let mut found: Vec<(usize, usize, Value)> = (0..memories.len())
        .filter(|&i| in_force(i) && !memories[i].applies_to.is_empty())
        .filter_map(|i| {
            let u = uses.get(&memories[i].id.to_string())?;
            let (count, shown) = test(u)?;
            Some((i, count, shown))
        })
        .collect();
    found.sort_by(|(a, ca, _), (b, cb, _)| {
        cb.cmp(ca)
            .then_with(|| memories[*a].id.cmp(&memories[*b].id))
    });
    let mut members = Vec::with_capacity(found.len());
    let mut fields = HashMap::with_capacity(found.len());
    for (i, _, shown) in found {
        members.push(i);
        fields.insert(i, json!({"applies_to":memories[i].applies_to,"use":shown}));
    }
    Listed { members, fields }
}

/// The memory's code spans that read as a target, in stored form and
/// deduplicated: a hint for the agent, which proposes targets from the
/// whole text. A span with no space and a `/` is tried as a path, any
/// other as a command.
fn spans(memory: &Memory) -> Vec<AppliesTo> {
    let mut found = Vec::new();
    for text in [&memory.title, &memory.content, &memory.context] {
        for span in text.split('`').skip(1).step_by(2) {
            let given = if !span.contains(char::is_whitespace) && span.contains('/') {
                AppliesTo::path(span)
            } else {
                AppliesTo::command(span)
            };
            if let Ok(stored) = applies_to::normalized(&[given])
                && let Some(one) = stored.into_iter().next()
                && !found.contains(&one)
            {
                found.push(one);
            }
        }
    }
    found.truncate(target::MAX_TARGETS);
    found
}

/// Records that the user chose no targets for each memory in `ids`, all of
/// them stored with none: the count of new records, or why none was made.
pub(super) fn decline(conn: &Connection, ids: &[Uuid]) -> Result<Result<usize, String>> {
    for id in ids {
        let targets: Option<String> = conn
            .query_row(
                "SELECT applies_to FROM memories WHERE id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .ok();
        match targets.as_deref() {
            None => return Ok(Err("Memory does not exist".into())),
            Some("[]") => {}
            Some(_) => {
                return Ok(Err(format!(
                    "{id} has targets; no_targets is for a memory with none. To drop its targets, update it with applies_to: []"
                )));
            }
        }
    }
    let mut added = 0;
    for id in ids {
        added += conn.execute(
            "INSERT OR IGNORE INTO memory_no_targets(memory) VALUES (?1)",
            [id.to_string()],
        )?;
    }
    Ok(Ok(added))
}
