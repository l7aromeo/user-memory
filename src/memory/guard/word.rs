//! One word of a guard against one word of a step.

use super::line::{Role, Word, in_word, is_flag, placeholder};
use super::seen;

/// The marks that join names into one word: a path, a list, a setting, an
/// account at a host, a port or a tag, an address's query.
pub(super) const JOINTS: [char; 8] = ['/', '\\', ',', '=', '@', ':', '?', '#'];

/// What parts the folders of a path, on Unix and on Windows.
pub(super) const FOLDERS: [char; 2] = ['/', '\\'];

/// Where a guard's word may start and end inside a step's word, the widest
/// first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    /// At a joint, and it may end at a dot too: `raw` in `media/raw.mov`.
    Dot,
    /// At a joint: `raw` in `media/raw/a.mov`.
    Joint,
    /// Nowhere: the whole word.
    Whole,
}

/// The text each placeholder stands for in a step, by its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Given(Vec<(String, String)>);

impl Given {
    pub(super) fn get(&self, name: &str) -> Option<&str> {
        let found = self.0.iter().find(|(known, _)| known == name)?;
        Some(&found.1)
    }

    pub(super) fn set(&mut self, name: &str, text: &str) {
        match self.0.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => text.clone_into(known),
            None => self.0.push((name.to_owned(), text.to_owned())),
        }
    }

    /// Adds what `other` gives; a name both have keeps `other`'s text.
    pub(super) fn add(&mut self, other: &Self) {
        for (name, text) in &other.0 {
            self.set(name, text);
        }
    }

    /// Whether no name stands for two texts in the two.
    pub(super) fn agrees(&self, other: &Self) -> bool {
        let mut names = self.0.iter();
        names.all(|(name, text)| other.get(name).is_none_or(|known| known == text))
    }
}

/// A stretch of a guard's word.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    Placeholder(String),
}

/// A word of a guard, read once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(super) text: String,
    pub(super) role: Role,
    /// The text in its pieces, without a leading `./` and a closing `/`.
    pieces: Vec<Piece>,
    /// It begins with a dot: the ending of a name, such as `.pdf`.
    ending: bool,
    /// It has a dot inside: also the end of a longer name, such as
    /// `acme.example` in `www.acme.example`.
    dotted: bool,
    /// The runs of its longest text, which a command must have to hold it
    /// ([`seen::Seen`]). An option may stand as one letter among others, so
    /// it asks for none.
    pub(super) runs: Vec<usize>,
}

impl Wanted {
    pub(super) fn new(word: Word<'_>) -> Self {
        let bare = bare(word.text);
        let mut around = [None; 2];
        let dotted = bare.chars().any(|c| {
            let dotted = in_word(c) && around[1] == Some('.') && around[0].is_some_and(in_word);
            around = [around[1], Some(c)];
            dotted
        });
        let pieces = pieces(bare);
        let texts = pieces.iter().filter_map(|piece| match piece {
            Piece::Text(text) => Some(seen::fold(text)),
            Piece::Placeholder(_) => None,
        });
        let longest = texts.max_by_key(String::len);
        let longest = longest.filter(|_| !word.is_flag());
        Self {
            text: word.text.to_owned(),
            role: word.role,
            runs: seen::runs(&longest.unwrap_or_default()).collect(),
            pieces,
            ending: bare.starts_with('.'),
            dotted,
        }
    }

    pub(super) fn is_flag(&self) -> bool {
        self.role == Role::Own && is_flag(&self.text)
    }

    /// Whether it has a placeholder.
    pub(super) fn open(&self) -> bool {
        let mut pieces = self.pieces.iter();
        pieces.any(|piece| matches!(piece, Piece::Placeholder(_)))
    }

    /// Whether it is one placeholder and nothing else.
    pub(super) fn is_placeholder(&self) -> bool {
        placeholder(&self.text) == Some(self.text.len())
    }

    /// The same word, as it is found in a step whose redirections don't
    /// matter.
    pub(super) fn plain(mut self) -> Self {
        self.role = Role::Own;
        self
    }

    /// Whether the step's `word` is what this one asks for; the texts its
    /// placeholders stand for join `given`.
    ///
    /// A word is made of parts, joined by [`JOINTS`]: `db/a.sql` holds `db`,
    /// `app@host:22` holds `host`. This word may be any run of them, as far
    /// as `edge` lets it. An option's name and the value written onto a
    /// short one count too, and with `quoted` a word inside quoted text. A
    /// placeholder is a word, or a part of one where it may be empty, and
    /// the same name stands for the same text. Letter case counts only in
    /// options.
    pub(super) fn takes(
        &self,
        word: Word<'_>,
        given: &mut Given,
        edge: Edge,
        quoted: bool,
    ) -> bool {
        if (self.role == Role::File) != (word.role == Role::File) {
            return false;
        }
        let word = bare(word.text);
        if self.open() {
            return self.fills(word, given, edge);
        }
        let text = self.pieces.first().map_or("", |piece| match piece {
            Piece::Text(text) | Piece::Placeholder(text) => text,
        });
        let flag = text.starts_with('-');
        let spaced = word.contains(char::is_whitespace);
        text == word
            || !flag && text.to_lowercase() == word.to_lowercase()
            || !spaced
                && (self.stands_in(word, text, edge)
                    || glued(word).is_some_and(|value| self.stands_in(value, text, edge))
                    || !flag
                        && word
                            .strip_prefix("--")
                            .is_some_and(|name| self.stands_in(name, text, edge)))
            || quoted
                && (spaced || word.contains(['(', ')', '\'', '"']))
                && find_word(word, text, 0).is_some()
    }

    /// Whether `text` is a run of `word`'s parts.
    fn stands_in(&self, word: &str, text: &str, edge: Edge) -> bool {
        let fold = !text.starts_with('-');
        places(word).any(|at| {
            self.may_start(word, at, edge)
                && after(word, at, text, fold).is_some_and(|end| may_end(word, end, edge))
        })
    }

    /// Whether `word` fits the placeholders and the text around them. The
    /// first place that fits counts, and there each placeholder, from the
    /// left, stands for as much as it can.
    fn fills(&self, word: &str, given: &mut Given, edge: Edge) -> bool {
        let flag = matches!(self.pieces.first(), Some(Piece::Text(text)) if text.starts_with('-'));
        if word.starts_with('-') && !flag && !below_zero(word) {
            return false;
        }
        // A placeholder that is the whole word is never empty.
        let least = usize::from(self.pieces.len() == 1);
        // For each piece, whether the pieces from it on fit at each place.
        let ends = word.len() + 1;
        let mut fits = vec![vec![false; ends]; self.pieces.len() + 1];
        for at in places(word) {
            fits[self.pieces.len()][at] = may_end(word, at, edge);
        }
        for (n, piece) in self.pieces.iter().enumerate().rev() {
            let last = fits[n + 1].iter().rposition(|&fit| fit);
            for at in places(word) {
                fits[n][at] = match piece {
                    Piece::Text(text) => {
                        after(word, at, text, !flag).is_some_and(|end| fits[n + 1][end])
                    }
                    Piece::Placeholder(_) => last.is_some_and(|last| last >= at + least),
                };
            }
        }
        let start = places(word).find(|&at| fits[0][at] && self.may_start(word, at, edge));
        let Some(mut at) = start else {
            return false;
        };
        let mut found = Given::default();
        for (n, piece) in self.pieces.iter().enumerate() {
            let end = match piece {
                Piece::Text(text) => after(word, at, text, !flag),
                Piece::Placeholder(_) => fits[n + 1].iter().rposition(|&fit| fit),
            };
            let end = end.unwrap_or(at);
            if let Piece::Placeholder(name) = piece {
                found.set(name, &word[at..end]);
            }
            at = end;
        }
        let agrees = found.agrees(given);
        if agrees {
            given.add(&found);
        }
        agrees
    }

    fn may_start(&self, word: &str, at: usize, edge: Edge) -> bool {
        let Some(before) = word[..at].chars().next_back() else {
            return true;
        };
        edge != Edge::Whole
            && (self.ending || JOINTS.contains(&before) || self.dotted && before == '.')
    }

    /// Whether it is one of the letters of `word`: `-r` in `-rf`.
    pub(super) fn is_letter_of(&self, word: Word<'_>) -> bool {
        self.role == Role::Own && word.role == Role::Own && is_letter_of(&self.text, word.text)
    }

    /// Where it ends inside a quoted text, looked for from `start`.
    pub(super) fn inside(&self, word: Word<'_>, start: usize) -> Option<usize> {
        if self.role == Role::File && word.role != Role::File
            || self.open()
            || !word.text.contains(char::is_whitespace)
        {
            return None;
        }
        find_word(word.text, &self.text, start).filter(|&end| end > 0)
    }
}

/// See [`Wanted::is_letter_of`]. At most four letters stand together: a
/// longer word after one dash is an option's name, such as `-chdir`.
fn is_letter_of(letter: &str, word: &str) -> bool {
    let (Some(letter), Some(letters)) = (letter.strip_prefix('-'), word.strip_prefix('-')) else {
        return false;
    };
    letter.len() == 1
        && letter.starts_with(|c: char| c.is_ascii_alphabetic())
        && (2..=4).contains(&letters.len())
        && letters.chars().all(|c| c.is_ascii_alphabetic())
        && letters.contains(letter)
}

/// The value written onto a short option: `prod-db` in `-hprod-db`, `5432`
/// in `-i:5432`. Fewer than three characters are more options.
pub(super) fn glued(word: &str) -> Option<&str> {
    let mut chars = word.strip_prefix('-')?.chars();
    let rest = chars
        .next()
        .filter(char::is_ascii_alphabetic)
        .map(|_| chars.as_str())?;
    if rest.contains('\n') {
        return None;
    }
    rest.strip_prefix([':', '='])
        .filter(|value| value.starts_with(in_word))
        .or_else(|| (rest.chars().take(3).filter(|&c| in_word(c)).count() == 3).then_some(rest))
}

/// `word` without a leading `./` and a closing `/`, in either system's
/// paths, unless nothing is left.
pub(super) fn bare(word: &str) -> &str {
    let mut bare = word.trim_end_matches(FOLDERS);
    while let Some(rest) = bare
        .strip_prefix('.')
        .and_then(|rest| rest.strip_prefix(FOLDERS))
    {
        bare = rest;
    }
    if bare.is_empty() { word } else { bare }
}

/// Whether `word` is a number below zero, which is no option.
fn below_zero(word: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    word.strip_prefix('-')
        .is_some_and(|number| match number.split_once(['.', ',']) {
            Some((whole, part)) => digits(whole) && digits(part),
            None => digits(number),
        })
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(next) = rest.chars().next() {
        if let Some(len) = placeholder(rest) {
            if !plain.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut plain)));
            }
            pieces.push(Piece::Placeholder(rest[1..len - 1].to_owned()));
            rest = &rest[len..];
        } else {
            plain.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        pieces.push(Piece::Text(plain));
    }
    pieces
}

/// The places between the characters of `text`, both ends among them.
fn places(text: &str) -> impl Iterator<Item = usize> {
    text.char_indices().map(|(at, _)| at).chain([text.len()])
}

/// Where `text` ends in `word` when it stands at `at`.
fn after(word: &str, at: usize, text: &str, fold: bool) -> Option<usize> {
    let mut chars = word[at..].chars();
    for wanted in text.chars() {
        let c = chars.next()?;
        if c != wanted && !(fold && c.to_lowercase().eq(wanted.to_lowercase())) {
            return None;
        }
    }
    Some(word.len() - chars.as_str().len())
}

fn may_end(word: &str, at: usize, edge: Edge) -> bool {
    word[at..].chars().next().is_none_or(|next| match edge {
        Edge::Dot => JOINTS.contains(&next) || next == '.',
        Edge::Joint => JOINTS.contains(&next),
        Edge::Whole => false,
    })
}

/// Where `text` ends in `within`, from `start` on, where no letter or digit
/// touches it.
fn find_word(within: &str, text: &str, start: usize) -> Option<usize> {
    places(&within[start..])
        .map(|at| start + at)
        .filter(|&at| !within[..at].ends_with(in_word))
        .find_map(|at| {
            after(within, at, text, true).filter(|&end| !within[end..].starts_with(in_word))
        })
}
