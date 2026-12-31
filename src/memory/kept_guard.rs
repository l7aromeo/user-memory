//! A memory's guard (#371) as the store and exports carry it: the entries
//! as the agent wrote them. How each is read is not kept: it is settled
//! again from the entry's examples where a guard is used, so a better
//! reading reaches every guard with no change to the store.
//!
//! A guard is `None` where nobody has written one, and empty where the
//! agent said that no step can show the rule broken, so that it is not
//! asked for again.

use super::guard::{Entry, MAX_ENTRIES};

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
    text.and_then(|text| serde_json::from_str::<Vec<Entry>>(text).ok())
        .filter(|guard| too_large(guard).is_none())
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
