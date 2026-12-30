//! The kind of a step: its words with the paths, numbers and texts left
//! out, so that "always fine" on one step covers the next one like it.
//! `wc -l a/b.md` and `wc -l a/c.md` are one kind; `yq .x a.yaml` and
//! `yq -i .x a.yaml` are two.

use super::line::{Role, Word, in_word};
use super::seen::fold;
use super::word::{FOLDERS, Given, JOINTS, Wanted, glued};
use super::{Settled, Step};
use std::collections::BTreeSet;

/// Stands for a path, a number or a text in a [`Kind`].
const LEFT_OUT: &str = "…";

/// The words one command of a step is told by.
pub(crate) type Kind = Vec<String>;

impl Settled {
    /// The kind of each command of `step` that has all the entry's words;
    /// none when that can't be told, as for a command that reads a
    /// here-document, which may be any script.
    pub(crate) fn kinds(&self, step: &Step) -> BTreeSet<Kind> {
        let wanted: Vec<&Wanted> = self.words.step.iter().flatten().collect();
        let mut kinds = BTreeSet::new();
        for part in &step.parts {
            let mut found = vec![false; wanted.len()];
            let mut kind = Kind::new();
            for (k, word) in part.words().enumerate() {
                let mut own = None;
                for (n, wanted) in wanted.iter().enumerate() {
                    if self.names(wanted, word) {
                        found[n] = true;
                        if !wanted.is_flag() {
                            own = own.or(Some(*wanted));
                        }
                    }
                }
                kind.push(match own {
                    Some(wanted) => named_as(&wanted.text, word.text),
                    None if word.is_flag() => word.text.to_owned(),
                    None if k == 0 => word
                        .text
                        .rsplit(FOLDERS)
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                    None if word.role == Role::Own && is_name(word.text) => word.text.to_owned(),
                    None => LEFT_OUT.to_owned(),
                });
            }
            if part.documents().len() > 0 {
                for (n, wanted) in wanted.iter().enumerate() {
                    found[n] |= part.documents().any(|text| self.names(wanted, text));
                }
            }
            if found.iter().all(|&found| found) {
                if part.documents().len() > 0 {
                    return BTreeSet::new();
                }
                kinds.insert(kind);
            }
        }
        kinds
    }

    /// What "always fine" on `step` keeps, or nothing when it isn't taken:
    /// only an entry that lists fine uses in `unless` takes it, and never
    /// for the kind of a known break.
    pub(crate) fn always_fine(&self, step: &Step) -> Option<BTreeSet<Kind>> {
        let kinds = self.kinds(step);
        let mut breaks = self.entry.holds.iter();
        let taken = !self.entry.unless.is_empty()
            && !kinds.is_empty()
            && !breaks.any(|held| !self.kinds(&Step::read(held)).is_disjoint(&kinds));
        taken.then_some(kinds)
    }

    /// Whether every command of `step` that has the entry's words is of a
    /// kind in `fine`.
    pub(crate) fn is_fine(&self, step: &Step, fine: &BTreeSet<Kind>) -> bool {
        let kinds = self.kinds(step);
        !kinds.is_empty() && kinds.is_subset(fine)
    }

    fn names(&self, wanted: &Wanted, word: Word<'_>) -> bool {
        let takes = |word| wanted.takes(word, &mut Given::default(), self.reading.edge, true);
        wanted.is_letter_of(word)
            || takes(word)
            || word.role == Role::Own
                && glued(word.text).is_some_and(|value| takes(Word::plain(value)))
    }
}

/// The guard's word as this step has it: itself between joints, else the
/// whole name it is a piece of, so `cat .env.example` is not `cat .env`.
fn named_as(wanted: &str, word: &str) -> String {
    let (wanted, word) = (
        fold(wanted.trim_end_matches(FOLDERS)),
        fold(word.trim_end_matches(FOLDERS)),
    );
    let whole = word.match_indices(&wanted).any(|(at, _)| {
        let (before, after) = (&word[..at], &word[at + wanted.len()..]);
        (before.is_empty() || before.ends_with(JOINTS))
            && (after.is_empty() || after.starts_with(JOINTS))
    });
    if whole {
        return wanted;
    }
    let mut names = word.split(JOINTS);
    let name = names.find(|name| name.contains(&wanted));
    name.unwrap_or(&word).to_owned()
}

/// Whether `word` is a name rather than a path, a number or a text.
fn is_name(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| in_word(c) || c == '-')
}
