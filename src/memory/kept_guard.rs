//! A memory's guard (#371) as the store and exports carry it: the entries
//! as the agent wrote them. How each is read is not kept: it is settled
//! again from the entry's examples where a guard is used, so a better
//! reading reaches every guard with no change to the store.
//!
//! A guard is `None` where nobody has written one, and empty where the
//! agent said that no step can show the rule broken, so that it is not
//! asked for again.

use super::guard::{self, Entry, MAX_ENTRIES, Step};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::str::FromStr;

/// The most characters one guard's texts have together. The longest of the
/// 440 guards in `tests/fixtures/guards` has 2,304; the rest is room for
/// the steps kept as examples as they happen, and the hook reads every
/// guard of a scope before each step.
pub(super) const MAX_CHARS: usize = 8_000;

/// What a guard of another shape is told.
pub(super) const SHAPE: &str = "guard must be a list of entries, each with step and, as lists, unless, after, holds and passes; an empty list says that no step can show the rule broken";

/// Why a guard is too large to keep, if it is.
pub(super) fn too_large(guard: &[Entry]) -> Option<String> {
    if guard.len() > MAX_ENTRIES {
        return Some(format!(
            "guard has {} entries, and at most {MAX_ENTRIES} are kept; name what they share",
            guard.len()
        ));
    }
    let chars: usize = guard
        .iter()
        .flat_map(texts)
        .map(|t| t.chars().count())
        .sum();
    (chars > MAX_CHARS).then(|| {
        format!("guard has {chars} characters, and at most {MAX_CHARS} are kept; shorten its examples, and leave out those that show the same")
    })
}

/// A guard as a write may keep it.
#[derive(Debug)]
pub(super) struct Checked {
    pub(super) guard: Vec<Entry>,
    /// The known breaks it stops without saying so, each added to `holds`.
    carried: Vec<String>,
    /// What to look at again in it, though it works.
    advice: Option<String>,
}

impl Checked {
    /// What a write's reply says of the guard it kept.
    pub(super) fn echo(&self) -> Value {
        let mut echo = json!({"kept": true, "entries": self.guard.len()});
        if !self.carried.is_empty() {
            echo["also_holds"] = json!(self.carried);
        }
        if let Some(advice) = &self.advice {
            echo["look_again"] = json!(advice);
        }
        echo
    }
}

/// `given` as a write may keep it, or everything wrong with it: each entry
/// tried on its own examples, and the guard on `known`, the steps already
/// known to break the rule. It must stop each of those, and one it does not
/// list is added to the entry that stops it, so that no later change of the
/// guard lets it through either.
pub(super) fn check(given: &[Entry], known: &[String]) -> Result<Checked, Vec<String>> {
    if let Some(reason) = too_large(given) {
        return Err(vec![reason]);
    }
    let (settled, mut refused) = guard::accept(given);
    let mut guard = given.to_vec();
    let mut carried = Vec::new();
    // An entry that is refused may be the one meant to stop a known break,
    // so those are looked at once every entry works.
    if refused.is_empty() {
        for step in known {
            if guard.iter().any(|entry| entry.holds.contains(step)) {
                continue;
            }
            let read = Step::read(step);
            match settled.iter().position(|entry| entry.breaks(&read, &[])) {
                Some(at) => {
                    guard[at].holds.push(step.clone());
                    carried.push(step.clone());
                }
                None => refused.push(format!(
                    "{} is known to break this rule, and this guard lets it through",
                    Value::from(step.as_str())
                )),
            }
        }
    }
    if refused.is_empty() && !carried.is_empty() {
        // One more example can settle another reading, or be one too many.
        refused.extend(too_large(&guard));
        refused.extend(guard::accept(&guard).1);
    }
    if refused.is_empty() {
        Ok(Checked {
            guard,
            carried,
            advice: guard::advice(&settled),
        })
    } else {
        Err(refused)
    }
}

/// The steps `guard` says break its rule.
pub(super) fn breaks(guard: Option<&[Entry]>) -> Vec<String> {
    let entries = guard.unwrap_or_default().iter();
    entries.flat_map(|entry| entry.holds.clone()).collect()
}

/// The guard of a memory that takes the place of those with `guards`: every
/// entry once; empty when all of them say that no step can show the rule
/// broken, and none when nobody has said for one of them.
pub(super) fn merged(guards: &[Option<Vec<Entry>>]) -> Option<Vec<Entry>> {
    let mut all: Vec<Entry> = Vec::new();
    for entry in guards.iter().flatten().flatten() {
        if !all.contains(entry) {
            all.push(entry.clone());
        }
    }
    (!all.is_empty() || guards.iter().all(Option::is_some)).then_some(all)
}

/// The command line's `--guard`: the JSON a tool call gives.
#[derive(Clone, Debug)]
pub struct Typed(pub(super) Vec<Entry>);

impl FromStr for Typed {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        serde_json::from_str(text)
            .map(Self)
            .map_err(|error| format!("{SHAPE} ({error})"))
    }
}

/// Every text of an entry.
fn texts(entry: &Entry) -> impl Iterator<Item = &String> {
    let lists = [&entry.unless, &entry.after, &entry.holds, &entry.passes];
    std::iter::once(&entry.step).chain(lists.into_iter().flatten())
}

/// The column's text for `guard`, null where nobody has written one.
pub(super) fn column(guard: Option<&[Entry]>) -> Option<String> {
    guard.map(|guard| serde_json::to_string(guard).expect("a guard serializes as JSON"))
}

/// The guard a column's text holds. One that can't be read or that no write
/// would keep, which only another program writes, counts as none: every
/// reader of the store goes through here, a rule is worth more than its
/// guard, and an export must hold nothing that an import refuses.
pub(super) fn from_column(text: Option<&str>) -> Option<Vec<Entry>> {
    text.and_then(|text| judged(text).ok())
}

/// The guard in `text`, or why it is none.
fn judged(text: &str) -> Result<Vec<Entry>, String> {
    let guard: Vec<Entry> =
        serde_json::from_str(text).map_err(|_| "it isn't a list of guard entries".to_owned())?;
    too_large(&guard).map_or(Ok(guard), Err)
}

/// The memories in force whose guard counts as none ([`from_column`]): the
/// id of each and what is wrong with its guard.
pub fn unusable_guards(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut kept = conn.prepare("SELECT id,guard FROM live_memories WHERE guard IS NOT NULL")?;
    let rows = kept.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
    let unusable = rows.filter_map(|row| match row {
        Ok((id, guard)) => judged(&guard).err().map(|why| Ok((id, why))),
        Err(error) => Some(Err(error)),
    });
    unusable.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(step: &str) -> Entry {
        Entry {
            step: step.to_owned(),
            holds: vec![format!("{step} now")],
            ..Entry::default()
        }
    }

    #[test]
    fn the_column_tells_no_guard_from_one_that_says_no_step_shows_it() {
        let written = [entry("crm delete")];
        for guard in [None, Some(&[][..]), Some(&written[..])] {
            let text = column(guard);
            assert_eq!(from_column(text.as_deref()).as_deref(), guard, "{text:?}");
        }
        assert_eq!(column(None), None);
        assert_eq!(column(Some(&[])).as_deref(), Some("[]"));
    }

    /// A known break the guard stops becomes an example of it, and can
    /// settle a wider reading, here one that looks into texts. The guard is
    /// tried again with it, so none is kept that stops an allowed step.
    #[test]
    fn a_guard_is_tried_again_with_a_break_added_to_it() {
        let mut note = entry("note prod");
        note.holds = vec!["note prod".to_owned()];
        note.passes = ["note <<'EOF'\nprod is fine\nEOF", "note dev", "mail prod"]
            .map(str::to_owned)
            .to_vec();
        assert!(check(std::slice::from_ref(&note), &[]).is_ok());
        let known = ["note \"prod now\"".to_owned()];
        let refused = check(&[note], &known).unwrap_err();
        assert!(refused[0].contains("also stops"), "{refused:?}");
    }

    #[test]
    fn a_merged_guard_says_no_step_shows_it_only_when_all_do() {
        let written = Some(vec![entry("crm delete")]);
        let unseen = Some(Vec::new());
        assert_eq!(merged(&[written.clone(), None, written.clone()]), written);
        assert_eq!(merged(&[unseen.clone(), written.clone()]), written);
        assert_eq!(merged(&[unseen.clone(), unseen.clone()]), unseen);
        assert_eq!(merged(&[unseen, None]), None, "nobody has said for one");
    }

    #[test]
    fn a_guard_too_large_is_told_what_to_do() {
        assert_eq!(too_large(&vec![entry("a"); MAX_ENTRIES]), None);
        let many = too_large(&vec![entry("a"); MAX_ENTRIES + 1]).unwrap();
        assert!(many.ends_with("name what they share"), "{many}");
        // Counted in characters, not bytes, over all of an entry's texts.
        let mut long = entry("a");
        long.holds.clear();
        long.passes = vec!["é".repeat(MAX_CHARS - 1)];
        assert_eq!(too_large(std::slice::from_ref(&long)), None);
        for list in 0..3 {
            let mut more = long.clone();
            [&mut more.unless, &mut more.after, &mut more.holds][list].push("b".to_owned());
            let said = too_large(&[more]).unwrap();
            assert!(said.contains("8001 characters"), "{said}");
        }
    }
}
