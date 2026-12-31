//! A memory's guard (#371): the words that show a step breaks the rule.
//!
//! The agent that hears a rule writes its guard, and here it is read, tried
//! on its own examples and compared with steps. Nothing here names a
//! program, a tool or a sample: whatever is specific comes from the user's
//! own memories. What is known is the shell's grammar ([`line`]) and how
//! names are joined into one word ([`word`]).
//!
//! `tests/guards.rs` compiles this module from its own files, so it uses
//! only std, dependencies, its own parts and [`crate::memory::line`].

mod find;
mod kind;
mod line;
mod refuse;
mod seen;
#[cfg(test)]
mod tests;
mod word;

pub(crate) use find::Reading;
pub(crate) use kind::Kind;
pub(crate) use refuse::{Refusal, advice};
pub(crate) use word::{Edge, Given};

use find::{Look, Shown, Texts};
use line::{Part, Role};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use word::Wanted;

/// The most entries one guard has. A rule that needs more lists the tools
/// around one thing, which one entry names better.
pub(crate) const MAX_ENTRIES: usize = 8;

/// The most groups a command's texts are judged in, each as one text. Every
/// group reads the whole command: 2,000 texts one by one take 0.2 s, and in
/// 16 groups 3 ms, which a hook may add to a step. People put a handful of
/// texts in a command; past 16 with a guard's words, one that is fine can
/// hide a break in its group.
const MAX_TEXTS: usize = 16;

/// The fewest different steps an entry says the rule allows. With one, a
/// rule about the speaker's volume was guarded with `set_volume` alone,
/// which stopped the television too.
pub(crate) const MIN_PASSES: usize = 3;

/// One entry of a guard.
// Its docs reach every session in the tools' schema, so they are short; how
// to write one comes with the reply that asks for it.
// An unknown field is refused, never dropped: a misspelled `unless` would
// make a guard that stops what its writer allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Words that break the rule, in order.
    pub step: String,
    /// Words that make the step fine; any one does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unless: Vec<String>,
    /// Earlier steps that make it fine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// Real steps to stop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<String>,
    /// Real steps to let through, at least three.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passes: Vec<String>,
}

/// A step an agent takes, as words.
#[derive(Clone, Debug)]
pub(crate) struct Step {
    pub(crate) parts: Vec<Part>,
}

impl Step {
    pub(crate) fn read(line: &str) -> Self {
        Self {
            parts: line::of_step(line),
        }
    }
}

/// An entry's words, read once for all steps.
#[derive(Clone, Debug)]
struct Words {
    /// The words of each part of its pipe.
    step: Vec<Vec<Wanted>>,
    unless: Vec<Vec<Wanted>>,
    after: Vec<Vec<Wanted>>,
}

impl Words {
    fn read(entry: &Entry, star: bool) -> Result<Self, Refusal> {
        let step = refuse::step_words(&entry.step, star)?;
        let unless = entry.unless.iter();
        let unless = unless.map(|text| refuse::unless_words(text, star));
        // A star in a step taken earlier took every file, so it stands for
        // itself there.
        let after = entry.after.iter().map(|text| {
            let parts = refuse::step_words(text, false)?;
            Ok(parts.into_iter().next().unwrap_or_default())
        });
        Ok(Self {
            step,
            unless: unless.collect::<Result<_, _>>()?,
            after: after.collect::<Result<_, _>>()?,
        })
    }
}

/// An entry read as its examples need it.
#[derive(Clone, Debug)]
pub(crate) struct Settled {
    pub(crate) entry: Entry,
    pub(crate) reading: Reading,
    /// Here-documents count only for an entry with a `holds` example that
    /// has its words inside a text. Otherwise a guard on `cat .env` would
    /// stop every file written with one that names `.env`.
    texts: Texts,
    /// An `unless` in another text than the words of `step` counts too,
    /// since a `passes` example is fine only by one.
    apart: bool,
    words: Words,
}

impl Settled {
    /// The entry in the first reading that gets every example right, or why
    /// none does.
    pub(crate) fn settle(entry: &Entry) -> Result<Self, Refusal> {
        if entry.holds.is_empty() {
            return Err(refuse::no_break(entry));
        }
        let chains =
            |steps: &[String]| -> Vec<Step> { steps.iter().map(|step| Step::read(step)).collect() };
        let (holds, passes) = (chains(&entry.holds), chains(&entry.passes));
        let mut closest: Option<Vec<usize>> = None;
        let mut fewest: Option<Vec<usize>> = None;
        for reading in Reading::all(entry)? {
            let mut settled = Self::read(entry, reading, &holds)?;
            let right = |settled: &Self| {
                holds.iter().all(|step| settled.breaks(step, &[]))
                    && !passes.iter().any(|step| settled.breaks(step, &[]))
            };
            if !right(&settled) && reading.quoted_clears {
                settled.apart = true;
                settled.apart = right(&settled);
            }
            let wrong = |steps: &[Step], held: bool| -> Vec<usize> {
                let steps = steps.iter().enumerate();
                steps
                    .filter(|(_, step)| settled.breaks(step, &[]) == held)
                    .map(|(at, _)| at)
                    .collect()
            };
            let missed = wrong(&holds, false);
            let (wrong, least) = if missed.is_empty() {
                (wrong(&passes, true), &mut fewest)
            } else {
                (missed, &mut closest)
            };
            if wrong.is_empty() {
                return Ok(settled);
            }
            if least.as_ref().is_none_or(|least| wrong.len() < least.len()) {
                *least = Some(wrong);
            }
        }
        Err(match (fewest, closest) {
            (Some(stopped), _) => refuse::stops_allowed(entry, &stopped),
            (None, missed) => {
                let first = missed.and_then(|missed| missed.first().copied());
                refuse::misses(entry, first.unwrap_or_default())
            }
        })
    }

    /// The entry in one reading, whatever its examples say.
    /// `holds` are its examples to stop, read as steps.
    pub(crate) fn read(entry: &Entry, reading: Reading, holds: &[Step]) -> Result<Self, Refusal> {
        let mut settled = Self {
            entry: entry.clone(),
            reading,
            texts: Texts::None,
            apart: false,
            words: Words::read(entry, reading.star)?,
        };
        let mut shown_with = |texts| {
            settled.texts = texts;
            holds.iter().all(|step| settled.breaks(step, &[]))
        };
        settled.texts = if shown_with(Texts::None) {
            Texts::Quoted
        } else if shown_with(Texts::Named) {
            Texts::Documents
        } else {
            Texts::Statement
        };
        Ok(settled)
    }

    /// Whether `step` breaks the rule, given what the placeholders of
    /// `after` stood for in the steps taken earlier ([`Self::taken`]).
    pub(crate) fn breaks(&self, step: &Step, earlier: &[Given]) -> bool {
        let wanted = &self.words.step;
        step.parts
            .windows(wanted.len())
            .enumerate()
            .any(|(at, span)| {
                if span[1..].iter().any(|part| !part.piped) {
                    return false;
                }
                let judge = |shown| self.judge(&step.parts[..at], span, earlier, shown);
                let Some(whole) = judge(Shown::All) else {
                    return false;
                };
                let texts = match span {
                    [part] if !self.apart => self.texts.places_in(part, &wanted[0]),
                    _ => Vec::new(),
                };
                if texts.is_empty() || judge(Shown::None).is_some() {
                    return whole;
                }
                let mut held = false;
                let mut groups = texts.chunks(texts.len().div_ceil(MAX_TEXTS));
                let breaks = groups.any(|group| {
                    let judged = judge(Shown::Between(group[0], group[group.len() - 1]));
                    held |= judged.is_some();
                    judged == Some(true)
                });
                // The words may also stand in several texts together.
                breaks || !held && whole
            })
    }

    /// Whether the commands of `span` break the rule with the texts that are
    /// `shown`; `None` when they don't hold its words.
    fn judge(
        &self,
        before: &[Part],
        span: &[Part],
        earlier: &[Given],
        shown: Shown,
    ) -> Option<bool> {
        let mut given = Given::default();
        for (wanted, part) in self.words.step.iter().zip(span) {
            given.add(&find::fits(wanted, part, self.reading, self.texts, shown)?);
        }
        Some(
            !self.cleared(span, shown)
                && !earlier.iter().any(|taken| taken.agrees(&given))
                && !self.taken_in(before).any(|taken| taken.agrees(&given)),
        )
    }

    /// What `step` gives the placeholders of each `after` it takes: kept
    /// for the steps that follow it.
    pub(crate) fn taken(&self, step: &Step) -> Vec<Given> {
        self.taken_in(&step.parts).collect()
    }

    fn taken_in(&self, parts: &[Part]) -> impl Iterator<Item = Given> {
        let after = self.words.after.iter();
        after.flat_map(move |after| {
            parts.iter().filter_map(move |part| {
                find::fits(after, part, self.reading, self.texts, Shown::All)
            })
        })
    }

    /// Whether an `unless` makes the commands of `span` fine, in their own
    /// words or in a text that is `shown`.
    fn cleared(&self, span: &[Part], shown: Shown) -> bool {
        let Reading {
            edge,
            quoted_clears,
            ..
        } = self.reading;
        let look = Look {
            loose: true,
            edge,
            quoted: quoted_clears,
            options_quoted: quoted_clears,
            texts: self.texts,
        };
        self.words.unless.iter().any(|unless| {
            span.iter().any(|part| {
                let mut words = self.texts.words_of(part, shown);
                for word in words.iter_mut().filter(|word| word.role != Role::Document) {
                    word.role = Role::Own;
                }
                let mut given = Given::default();
                find::follows(unless, &words, &mut given, look, None)
            })
        })
    }
}

impl Reading {
    /// The words where they are used: the next plain word right after the
    /// first, whatever runs the command in front of it.
    const PLAIN: Self = Self {
        quoted: false,
        loose: false,
        edge: Edge::Dot,
        first: false,
        quoted_clears: false,
        star: false,
    };

    /// The first word too may stand inside a text, and then what makes the
    /// step fine may as well.
    const IN_TEXT: Self = Self {
        quoted: true,
        quoted_clears: true,
        ..Self::PLAIN
    };

    /// How several words are read, or one with an `unless`, which is a thing
    /// whose every other use breaks the rule. First come the readings that
    /// change one word's own limits, then those that let other words stand
    /// between, where `git push` is also found in `git stash push`, and last
    /// quoted text, which more often mentions a thing than uses it.
    const SEVERAL: [Self; 8] = [
        Self::PLAIN,
        Self {
            quoted_clears: true,
            ..Self::PLAIN
        },
        Self {
            first: true,
            ..Self::PLAIN
        },
        Self {
            edge: Edge::Joint,
            ..Self::PLAIN
        },
        Self {
            loose: true,
            ..Self::PLAIN
        },
        Self {
            loose: true,
            quoted_clears: true,
            ..Self::PLAIN
        },
        Self {
            loose: true,
            first: true,
            ..Self::PLAIN
        },
        Self::IN_TEXT,
    ];

    /// How one word alone is read: likelier a mention than a use unless it
    /// opens the step. It has no order to loosen and no `unless`.
    const ALONE: [Self; 4] = [
        Self {
            first: true,
            ..Self::PLAIN
        },
        Self::PLAIN,
        Self {
            edge: Edge::Joint,
            ..Self::PLAIN
        },
        Self::IN_TEXT,
    ];

    /// How an entry may be read, the likeliest first. Between two likely
    /// readings the wider goes first: too wide, it stops an allowed
    /// example, and too narrow it misses in silence. So a star is any text
    /// before it is itself.
    ///
    /// Every reading is there for a guard that needs it. One more would
    /// also be one more chance that a guard with the wrong words fits its
    /// examples by accident.
    pub(crate) fn all(entry: &Entry) -> Result<Vec<Self>, Refusal> {
        let step = refuse::step_words(&entry.step, true)?;
        let alone = step.iter().map(Vec::len).sum::<usize>() == 1 && entry.unless.is_empty();
        let order = if alone {
            &Self::ALONE[..]
        } else {
            &Self::SEVERAL
        };
        let starred =
            entry.step.contains('*') || entry.unless.iter().any(|text| text.contains('*'));
        let any_text = order.iter().filter(|_| starred).map(|&reading| Self {
            star: true,
            ..reading
        });
        Ok(any_text.chain(order.iter().copied()).collect())
    }
}

/// A guard's entries that work, and why each of the others is refused.
pub(crate) fn accept(entries: &[Entry]) -> (Vec<Settled>, Vec<String>) {
    let mut settled = Vec::new();
    let mut refused = Vec::new();
    if entries.len() > MAX_ENTRIES {
        refused.push(refuse::too_many());
    }
    for (n, entry) in entries.iter().take(MAX_ENTRIES).enumerate() {
        match refuse::few_passes(entry).map_or_else(|| Settled::settle(entry), Err) {
            Ok(entry) => settled.push(entry),
            Err(refusal) => refused.push(format!("guard[{n}] {refusal}")),
        }
    }
    (settled, refused)
}
