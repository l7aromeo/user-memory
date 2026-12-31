//! The words of a guard in one command of a step.

use super::line::{Part, Role, Word, is_text};
use super::word::{Edge, FOLDERS, Given, Wanted, glued, has_letter};

/// How a guard's words are read. The examples settle it
/// ([`super::Reading::all`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    /// The first word may also stand inside quoted text.
    pub(crate) quoted: bool,
    /// The words only have to come in order; otherwise the second plain
    /// word comes right after the first, past options and their values.
    pub(crate) loose: bool,
    pub(crate) edge: Edge,
    /// The first word opens the step; otherwise it may stand after others,
    /// so whatever runs a command in front of it needs no list.
    pub(crate) first: bool,
    /// A word inside quoted text may make a step fine.
    pub(crate) quoted_clears: bool,
    /// A star joined to a word is any text, as in a shell.
    pub(crate) star: bool,
}

/// The texts a guard's words are looked for in, besides a command's own
/// words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Texts {
    None,
    Quoted,
    /// Here-documents too, but the word after the first one only among the
    /// command's own: tells which of the next two an entry needs.
    Named,
    /// Here-documents too.
    Documents,
    /// The word after the first one is itself looked for in both, so it is no
    /// subcommand's name and other words may stand before its text: `DROP`
    /// in `mysql shop -e "DROP DATABASE shop"`.
    Statement,
}

impl Texts {
    fn has_documents(self) -> bool {
        matches!(self, Self::Named | Self::Documents | Self::Statement)
    }

    /// The words of a command, and the here-documents it reads when they
    /// count. A text that isn't `shown` keeps its place as an empty word.
    pub(super) fn words_of(self, part: &Part, shown: Shown) -> Vec<Word<'_>> {
        let documents = part.documents().filter(|_| self.has_documents());
        let mut words: Vec<Word<'_>> = part.words().chain(documents).collect();
        for (at, word) in words.iter_mut().enumerate() {
            let hidden = match shown {
                Shown::All => false,
                Shown::None => true,
                Shown::Between(first, last) => !(first..=last).contains(&at),
            };
            if hidden && is_text(word.text) {
                word.text = "";
            }
        }
        words
    }

    /// Where the texts that hold one of the words `wanted` stand among those
    /// of the command. Any other text adds nothing to its own words.
    pub(super) fn places_in(self, part: &Part, wanted: &[Wanted]) -> Vec<usize> {
        let holds = |word: Word<'_>| {
            let mut wanted = wanted.iter();
            wanted.any(|wanted| wanted.takes(word, &mut Given::default(), Edge::Dot, true))
        };
        let words = self.words_of(part, Shown::All).into_iter().enumerate();
        words
            .filter(|&(_, word)| is_text(word.text) && holds(word))
            .map(|(at, _)| at)
            .collect()
    }
}

/// Which of the texts a command carries, in quotes or as here-documents, are
/// looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    All,
    None,
    /// Those from the first of these places among its words to the last.
    Between(usize, usize),
}

/// What a command gives the placeholders of `wanted`, when it holds its
/// words as `reading` has them.
pub(super) fn fits(
    wanted: &[Wanted],
    part: &Part,
    reading: Reading,
    texts: Texts,
    shown: Shown,
) -> Option<Given> {
    let documents = texts.has_documents();
    let mut each = wanted.iter();
    if !each.all(|wanted| part.may_have(&wanted.runs, documents)) {
        return None;
    }
    let words = texts.words_of(part, shown);
    let in_text = texts != Texts::None;
    let Reading {
        quoted,
        loose,
        edge,
        first,
        ..
    } = reading;
    let quoted = quoted && in_text;
    let (opening, rest) = wanted.split_first()?;
    if opening.is_flag() {
        let mut given = Given::default();
        let look = Look {
            loose: true,
            edge,
            quoted: in_text,
            options_quoted: quoted,
            texts,
        };
        return follows(wanted, &words, &mut given, look, None).then_some(given);
    }
    let look = Look {
        loose,
        edge,
        quoted: in_text,
        options_quoted: false,
        texts,
    };
    for (k, &word) in words.iter().enumerate() {
        let own = word.role == Role::Own;
        let named = own
            .then(|| glued(word.text).or_else(|| word.text.strip_prefix("--")))
            .flatten()
            .filter(|name| !name.is_empty());
        if word.is_flag() && named.is_none() || first && own && assignment(word.text) {
            continue;
        }
        let plain = Word::plain(named.unwrap_or(word.text));
        let mut given = Given::default();
        let own = if first { Edge::Whole } else { edge };
        if opening.takes(plain, &mut given, own, quoted)
            || !opening.text.contains(FOLDERS)
                && opening.takes(program(plain), &mut given, Edge::Whole, quoted)
        {
            // Further words may stand in the same quoted text.
            let begun = quoted.then(|| opening.inside(plain, 0)).flatten();
            let begun = begun.map(|end| end + word.text.len() - plain.text.len());
            let after = if begun.is_some() { k } else { k + 1 };
            if follows(rest, &words[after..], &mut given, look, begun) {
                return Some(given);
            }
        }
        if first {
            break;
        }
    }
    None
}

/// How the words after a guard's first one are looked for.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// See [`Reading::loose`].
    pub(super) loose: bool,
    pub(super) edge: Edge,
    /// They may stand inside quoted text.
    pub(super) quoted: bool,
    /// Options may too. One belongs to the command it stands with, so in
    /// `git commit -m "explain --no-verify"` it is no option of `git`.
    pub(super) options_quoted: bool,
    /// See [`Texts::Named`] and [`Texts::Statement`].
    pub(super) texts: Texts,
}

/// Whether `words` hold what `wanted` asks for, in its order; options may
/// stand anywhere. Read tightly, the first other word comes right after the
/// guard's first one, past options and their values, or in a text after it
/// ([`Texts::Statement`]). `begun` is where the
/// guard's first word ends inside the quoted text `words` opens with, when
/// it was found there.
pub(super) fn follows(
    wanted: &[Wanted],
    words: &[Word<'_>],
    given: &mut Given,
    look: Look,
    begun: Option<usize>,
) -> bool {
    let Look {
        loose,
        edge,
        quoted,
        options_quoted,
        texts,
    } = look;
    let mut taken = vec![false; words.len()];
    let mut rest = Vec::with_capacity(wanted.len());
    let mut i = 0;
    while let Some(part) = wanted.get(i) {
        i += 1;
        if !part.is_flag() {
            rest.push(part);
            continue;
        }
        let is_option = |k: usize, given: &mut Given| {
            let quoted = options_quoted || begun.is_some() && k == 0;
            part.is_letter_of(words[k]) || part.takes(words[k], given, edge, quoted)
        };
        let mut free = (0..words.len()).filter(|&k| !taken[k]);
        // An option's value stands right after it, or is written onto it.
        if let Some(value) = wanted.get(i).filter(|value| !value.is_flag())
            && let Some((places, found)) = free.clone().find_map(|k| {
                let mut found = given.clone();
                if part
                    .glued_value(words[k])
                    .is_some_and(|glued| value.takes(glued, &mut found, edge, quoted))
                {
                    return Some((k..k + 1, found));
                }
                let follows = is_option(k, &mut found)
                    && words
                        .get(k + 1)
                        .is_some_and(|&word| value.takes(word, &mut found, edge, quoted));
                // Other options may share the letter's word.
                let start = if part.is_letter_of(words[k]) {
                    k + 1
                } else {
                    k
                };
                follows.then_some((start..k + 2, found))
            })
        {
            *given = found;
            taken[places].fill(true);
            i += 1;
        } else if let Some(at) = free.find(|&k| is_option(k, given)) {
            taken[at] = !part.is_letter_of(words[at]);
        } else if !part.letters().is_some_and(|mut letters| {
            letters.all(|letter| words.iter().any(|&word| has_letter(word, letter)))
        }) {
            return false;
        }
    }
    let mut rest = rest.into_iter().peekable();
    let mut start = 0;
    let mut text_at = begun;
    if begun.is_none()
        && !loose
        && let Some(next) = rest.next_if(|next| is_name(next))
    {
        let mut found = None;
        // Whether another word stands before, after which only a text counts.
        let mut passed = false;
        for (k, &word) in words.iter().enumerate() {
            if taken[k] || word.is_flag() {
                continue;
            }
            let named = next.takes(word, &mut Given::default(), edge, false);
            let counts = if named {
                !passed
            } else {
                texts != Texts::Named
            };
            if counts && next.takes(word, given, edge, quoted) {
                found = Some(k);
                break;
            }
            passed |= k == 0 || !words[k - 1].is_flag();
            if passed && texts != Texts::Statement {
                return false;
            }
        }
        let Some(k) = found else {
            return false;
        };
        text_at = quoted.then(|| next.inside(words[k], 0)).flatten();
        start = if text_at.is_some() { k } else { k + 1 };
    }
    for part in rest {
        // Several words of a guard may stand inside one quoted text, in
        // their order.
        if let Some(from) = text_at
            && start < words.len()
        {
            if quoted && let Some(further) = part.further_in(words[start], from, given, edge) {
                text_at = Some(further);
                continue;
            }
            start += 1;
        }
        let at =
            (start..words.len()).find(|&k| !taken[k] && part.takes(words[k], given, edge, quoted));
        let Some(at) = at else {
            return false;
        };
        text_at = quoted.then(|| part.inside(words[at], 0)).flatten();
        start = if text_at.is_some() { at } else { at + 1 };
    }
    true
}

/// Whether it can be a subcommand's name: it opens with a letter and is no
/// path.
fn is_name(wanted: &Wanted) -> bool {
    wanted.role == Role::Own
        && wanted.text.starts_with(|c: char| c.is_ascii_alphabetic())
        && !wanted.text.contains(FOLDERS)
}

/// Whether `word` sets a variable for the command after it (`ENV=prod`).
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(super::line::in_word)
    })
}

/// A program's name without its folder and, on Windows, its ending.
fn program(word: Word<'_>) -> Word<'_> {
    let name = word.text.rsplit(FOLDERS).next().unwrap_or(word.text);
    Word::plain(name.strip_suffix(".exe").unwrap_or(name))
}
