//! What the agent is told about a guard that doesn't work, or that likely
//! misses: which word failed, and what to write instead.

use super::find::{Shown, Texts};
use super::line::{self, CutOff, Word, placeholder};
use super::seen::fold;
use super::word::{Edge, Given, JOINTS, Wanted};
use super::{Entry, MAX_ENTRIES, MIN_PASSES, Settled, Step};
use std::collections::HashSet;
use std::fmt;

/// Why an entry is refused, as the agent reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal(String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `text` as JSON has it, for an example quoted in a refusal.
fn shown(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

pub(super) fn too_many() -> String {
    format!("a guard has at most {MAX_ENTRIES} entries; name what they share")
}

pub(super) fn no_break(entry: &Entry) -> Refusal {
    let step = &entry.step;
    Refusal(format!("`{step}`: give a real step to stop in `holds`"))
}

/// The refusal of an entry that says too little about where its rule ends.
/// An entry without a step to stop is refused for that first.
pub(super) fn few_passes(entry: &Entry) -> Option<Refusal> {
    let passes: HashSet<&String> = entry.passes.iter().collect();
    (!entry.holds.is_empty() && passes.len() < MIN_PASSES).then(|| {
        Refusal(format!(
            "`{}`: give at least {MIN_PASSES} different steps the rule allows in `passes`: other uses of the same thing, and the same step on another thing",
            entry.step
        ))
    })
}

/// The refusal of an entry that stops the allowed examples at `stopped`.
pub(super) fn stops_allowed(entry: &Entry, stopped: &[usize]) -> Refusal {
    let stopped: Vec<String> = stopped.iter().map(|&at| shown(&entry.passes[at])).collect();
    Refusal(format!(
        "`{}` also stops what you say the rule allows: {}. Name what sets it apart, in `step` or `unless`",
        entry.step,
        stopped.join(", ")
    ))
}

/// The refusal of an entry that lets its `holds` example at `missed`
/// through.
pub(super) fn misses(entry: &Entry, missed: usize) -> Refusal {
    let missed = &entry.holds[missed];
    Refusal(format!(
        "`{}` lets its own `holds` example through, {}: {}",
        entry.step,
        shown(missed),
        why_not(&entry.step, missed)
    ))
}

/// The words of a guard's text, in the parts of its pipe. With `star`, a
/// star joined to a word is any text.
fn read(text: &str, star: bool) -> Result<Vec<(Vec<Wanted>, bool)>, Refusal> {
    let mut quote = None;
    for c in text.chars() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '(' | ')') => {
                return Err(Refusal(format!(
                    "`{text}`: put the part with ( ) in quotes, as a shell needs"
                )));
            }
            _ => {}
        }
    }
    let starred = if star {
        any_text(text)
    } else {
        text.to_owned()
    };
    let parts = line::of_guard(&starred).map_err(|cut_off| {
        Refusal(match cut_off {
            CutOff::Quote => {
                format!("`{text}`: a quote in it is never closed; close it, or leave it out")
            }
            CutOff::Backslash => {
                format!("`{text}`: nothing follows its last backslash; leave it out")
            }
        })
    })?;
    Ok(parts
        .iter()
        .map(|part| (part.words().map(Wanted::new).collect(), part.piped))
        .collect())
}

/// The words of an entry's `step` or `after`, one list for each part of its
/// pipe.
pub(super) fn step_words(text: &str, star: bool) -> Result<Vec<Vec<Wanted>>, Refusal> {
    if text.trim().is_empty() {
        return Err(Refusal("an empty step names nothing".to_owned()));
    }
    let parts = read(text, star)?;
    if parts.is_empty() {
        return Err(Refusal(format!(
            "`{text}` names no word; write the words that break the rule"
        )));
    }
    if parts[1..].iter().any(|(_, piped)| !piped) {
        return Err(Refusal(format!(
            "`{text}`: a guard is one step or one pipe; give each step of a chain its own entry"
        )));
    }
    let mut words = parts.iter().flat_map(|(words, _)| words);
    if words.all(Wanted::is_placeholder) {
        return Err(Refusal(format!(
            "`{text}` would stop every step; name a word that only a breaking step has"
        )));
    }
    Ok(parts.into_iter().map(|(words, _)| words).collect())
}

/// The words of one `unless`.
pub(super) fn unless_words(text: &str, star: bool) -> Result<Vec<Wanted>, Refusal> {
    let parts = read(text, star)?;
    let words: Vec<Wanted> = parts
        .into_iter()
        .flat_map(|(words, _)| words)
        .map(Wanted::plain)
        .collect();
    if words.is_empty() {
        return Err(Refusal(format!(
            "unless `{text}` names no word; write what the fine step has"
        )));
    }
    Ok(words)
}

/// `text` with each star that is joined to a word, and each `**/`, as a
/// placeholder. A star that is a word of its own stands for itself, as in
/// `SELECT *`.
fn any_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let joins = |at: Option<usize>| {
        at.and_then(|at| chars.get(at))
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '\'' | '"'))
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let stars = chars[at..].iter().take_while(|&&c| c == '*').count();
        if stars == 0 {
            out.push(c);
            at += 1;
            continue;
        }
        // `**/` is any folders, none among them.
        let folders = usize::from(stars == 2 && chars.get(at + stars) == Some(&'/'));
        let end = at + stars + folders;
        if joins(at.checked_sub(1)) || joins(Some(end)) {
            out.push_str(&format!("<any{at}>"));
        } else {
            out.extend(&chars[at..end]);
        }
        at = end;
    }
    out
}

/// What of a guard's words the example doesn't have, and what to write
/// instead.
fn why_not(said: &str, example: &str) -> String {
    let parts = step_words(said, true).unwrap_or_default();
    let step = Step::read(example);
    let plain = |word: Word<'_>, wanted: &Wanted| {
        wanted.takes(
            Word::plain(word.text),
            &mut Given::default(),
            Edge::Dot,
            true,
        )
    };
    let wanted: Vec<Wanted> = parts.iter().flatten().cloned().map(Wanted::plain).collect();
    let have: Vec<Word> = step
        .parts
        .iter()
        .flat_map(|part| Texts::Statement.words_of(part, Shown::All))
        .collect();
    for wanted in &wanted {
        if have.iter().any(|&word| plain(word, wanted)) {
            continue;
        }
        let text = &wanted.text;
        if wanted.open() {
            return format!("nothing in that step fits `{text}`");
        }
        let lower = fold(text);
        let holds = |name: &&str| fold(name).contains(&lower);
        let Some(longer) = have.iter().map(|word| word.text).find(holds) else {
            return format!("that step has no `{text}`");
        };
        let mut names = longer.split(|c: char| JOINTS.contains(&c) || c.is_whitespace());
        let name = names.find(holds).unwrap_or(longer);
        let folded = fold(name);
        let before = if folded.starts_with(&lower) {
            ""
        } else {
            "<a>"
        };
        let first = folded.find(&lower).unwrap_or_default();
        let more = first + lower.len() < folded.len();
        let after = if more { "<b>" } else { "" };
        return format!(
            "`{text}` is only a piece of `{name}` there, so write `{before}{text}{after}`"
        );
    }
    let together = step.parts.iter().any(|part| {
        let mut wanted = wanted.iter();
        let words = Texts::Statement.words_of(part, Shown::All);
        wanted.all(|wanted| words.iter().any(|&word| plain(word, wanted)))
    });
    if !together && parts.len() == 1 {
        return "its words stand in different parts of that line. Each part of a chain, a pipe or `$( )` is a step of its own, so name one of them, or write a pipe as `a | b`".to_owned();
    }
    "its words are all there, but not in that order".to_owned()
}

/// What to look at again in a guard that works: one thing named behind
/// several other words, where the next one gets past. Of two words that fit
/// equally the later is the thing: in `docker rm db` and `podman rm db` that
/// is `db`, not `rm`.
pub(crate) fn advice(settled: &[Settled]) -> Option<String> {
    struct Named {
        thing: String,
        /// The words it stands behind, each once.
        behind: Vec<String>,
        /// The furthest it stands from the first word.
        depth: usize,
    }
    let mut named: Vec<Named> = Vec::new();
    for settled in settled {
        let step = step_words(&settled.entry.step, true).unwrap_or_default();
        let words: Vec<&str> = step
            .iter()
            .flatten()
            .filter(|word| !word.is_flag() || matches!(word.text.as_str(), "<" | ">"))
            .map(|word| word.text.as_str())
            .collect();
        for (depth, &thing) in words.iter().enumerate().skip(1) {
            if has_placeholder(thing) {
                continue;
            }
            let behind = words[..depth].join(" ");
            match named.iter_mut().find(|named| named.thing == thing) {
                Some(named) => {
                    if !named.behind.contains(&behind) {
                        named.behind.push(behind);
                    }
                    named.depth = named.depth.max(depth);
                }
                None => named.push(Named {
                    thing: thing.to_owned(),
                    behind: vec![behind],
                    depth,
                }),
            }
        }
    }
    // The first of equals: `max_by_key` alone gives the last.
    let named = named.iter().rev();
    let named = named.max_by_key(|named| (named.behind.len(), named.depth))?;
    if named.behind.len() < 2 {
        return None;
    }
    let thing = &named.thing;
    let uses: Vec<String> = named
        .behind
        .iter()
        .map(|behind| format!("`{behind} {thing}`"))
        .collect();
    Some(format!(
        "these entries stop {}, and any other step on `{thing}` gets past. If the rule protects `{thing}` itself, write one entry with `{thing}` alone and list in `unless` what may still be done with it. If only these steps break the rule, keep them",
        uses.join(", ")
    ))
}

fn has_placeholder(text: &str) -> bool {
    text.match_indices('<')
        .any(|(at, _)| placeholder(&text[at..]).is_some())
}
