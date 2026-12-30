//! A step as words: every step an agent takes reads as one line, whatever
//! the tool, and only the shell's own grammar is known here, never a
//! program.

use super::seen::Seen;
pub(super) use crate::memory::line::CutOff;
use crate::memory::line::{self, KEYWORDS, Token, copies_output, is_redirection};
use icu_properties::props::{EnumeratedProperty, LineBreak};
use std::sync::OnceLock;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::{UnicodeNormalization, is_nfc};

/// What a word is to its command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// It stands among the command's own words.
    Own,
    /// It is read into the command: the `a.txt` of `< a.txt`.
    Input,
    /// The command writes it: the `a.txt` of `> a.txt`.
    Output,
    /// It is a here-document's body.
    Document,
}

/// A word of a step or of a guard, without its quotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Word<'a> {
    pub(crate) text: &'a str,
    pub(crate) role: Role,
}

impl<'a> Word<'a> {
    pub(super) fn plain(text: &'a str) -> Self {
        Self {
            text,
            role: Role::Own,
        }
    }

    /// Whether it is an option or a redirection's sign, which may stand
    /// anywhere in a step.
    pub(super) fn is_flag(self) -> bool {
        self.role == Role::Own && is_flag(self.text)
    }
}

/// See [`Word::is_flag`]. A placeholder opens as a redirection does and is
/// neither.
pub(super) fn is_flag(text: &str) -> bool {
    matches!(text, "<" | ">")
        || text.starts_with("<&")
        || text.starts_with(">&")
        || text.len() > 1 && text.starts_with('-')
}

/// One command of a line, or the step a redirection amounts to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Part {
    words: Vec<(String, Role)>,
    /// The here-documents it reads, itself or through what it substitutes.
    /// They are apart from its words, since few guards look into them.
    documents: Vec<String>,
    /// What a guard's words are looked up in first, made when one is.
    seen: OnceLock<Seen>,
    /// The same for [`Self::documents`].
    seen_in_documents: OnceLock<Seen>,
    /// Whether a pipe feeds it.
    pub(crate) piped: bool,
}

impl Part {
    pub(crate) fn words(&self) -> impl ExactSizeIterator<Item = Word<'_>> + Clone {
        self.words
            .iter()
            .map(|(text, role)| Word { text, role: *role })
    }

    /// The here-documents it reads, each as one word.
    pub(crate) fn documents(&self) -> impl ExactSizeIterator<Item = Word<'_>> + Clone {
        self.documents.iter().map(|text| Word {
            text,
            role: Role::Document,
        })
    }

    /// Whether it may have a word with all of `runs` ([`Seen`]), or a
    /// here-document with them when `documents` count.
    pub(super) fn may_have(&self, runs: &[usize], documents: bool) -> bool {
        runs.is_empty()
            || {
                let seen = self.seen.get_or_init(|| Seen::of(self.words()));
                seen.may_have(runs)
            }
            || documents && !self.documents.is_empty() && {
                let seen = &self.seen_in_documents;
                let seen = seen.get_or_init(|| Seen::of(self.documents()));
                seen.may_have(runs)
            }
    }
}

/// The parts of a step. A redirection is also the step it amounts to:
/// `> a.txt` is `edit a.txt`, and `< a.txt` is `read a.txt`. A quote nothing
/// closes runs to the end of the line, so such a step still gets a verdict.
pub(super) fn of_step(line: &str) -> Vec<Part> {
    parts(line, line::read(line), true)
}

/// The parts of a guard's text, where a placeholder (`<name>`) belongs to
/// its word instead of redirecting anything.
pub(super) fn of_guard(text: &str) -> Result<Vec<Part>, CutOff> {
    let tokens = line::read_pattern(text, placeholder)?;
    Ok(parts(text, tokens, false))
}

/// The length of the placeholder `text` opens with: `<`, a letter, then
/// letters, digits, `_` and `-`, and `>`.
pub(super) fn placeholder(text: &str) -> Option<usize> {
    let name = text.strip_prefix('<')?;
    let end = name.find('>')?;
    let name = &name[..end];
    (name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| in_word(c) || c == '-'))
    .then_some(end + 2)
}

/// Whether `c` is what a word is made of: a letter, a digit or `_`, a sign
/// that stands on a letter, such as a vowel's in Hindi or an accent, or a
/// joiner between two letters.
pub(super) fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || is_joined(c)
}

/// Whether `c` belongs to the letter before it: a sign that stands on it, or
/// a joiner.
fn is_joined(c: char) -> bool {
    const JOINERS: [char; 2] = ['\u{200c}', '\u{200d}'];
    is_combining_mark(c) || JOINERS.contains(&c)
}

/// Whether `c` is a letter of a script written without spaces, such as
/// Chinese, Japanese or Thai: one where a line may break between two
/// letters, or only a dictionary tells where.
pub(super) fn is_unspaced(c: char) -> bool {
    !c.is_ascii()
        && matches!(
            LineBreak::for_char(c),
            LineBreak::Ideographic
                | LineBreak::ConditionalJapaneseStarter
                | LineBreak::ComplexContext
        )
        && in_word(c)
}

/// Whether a word that ends in `last` goes on in `next`, the character after
/// it. A sign there stands on the word's own last letter.
pub(super) fn goes_on(last: Option<char>, next: Option<char>) -> bool {
    next.is_some_and(is_joined) || is_one_word(last, next)
}

/// Whether two characters side by side are of one word. Where one of them is
/// written without spaces that can't be told, and a word is taken to end
/// between them: an allowed example corrects what is found too widely.
pub(super) fn is_one_word(one: Option<char>, other: Option<char>) -> bool {
    let joins = |c: Option<char>| c.is_some_and(|c| in_word(c) && !is_unspaced(c));
    joins(other) && !one.is_some_and(is_unspaced)
}

/// Whether `word` holds a text rather than a name: it has a space, or
/// letters that are written without any.
pub(super) fn is_text(word: &str) -> bool {
    word.contains(|c: char| c.is_whitespace() || is_unspaced(c))
}

/// `text` with each letter and its signs in the one form they have. `é` is
/// written as one character or as `e` with an accent, which macOS uses in
/// file names. Only a word already read is changed: a few characters turn
/// into ones a shell acts on.
fn composed(text: String) -> String {
    if is_nfc(&text) {
        text
    } else {
        text.nfc().collect()
    }
}

/// The parts of a line, each command's words with its redirections among
/// them and a long option split from its value. With `changes`, what a pipe
/// substitutes comes before it, since that runs first, and the steps its
/// redirections amount to after it.
fn parts(text: &str, tokens: Vec<Token>, changes: bool) -> Vec<Part> {
    let mut line = Line {
        changes,
        ..Line::default()
    };
    // What the next word is to the operator before it: the kind of step on
    // that file, or the number it copies or closes.
    let mut redirects: Option<&'static str> = None;
    for token in tokens {
        let word = match token {
            Token::Substitution(tokens) => {
                line.substitute(parts(text, tokens, changes));
                continue;
            }
            Token::Document(document) => {
                if !document.body.is_empty() {
                    let body = text[document.body].to_owned();
                    line.part.documents.push(composed(body));
                }
                line.substitute(parts(text, document.substitutions, changes));
                continue;
            }
            Token::Operator(operator) if is_redirection(operator) => {
                let sign = if operator.contains('<') { "<" } else { ">" };
                redirects = match operator {
                    "<" => Some("read"),
                    ">&" | "<&" => Some(operator),
                    // The word after it is text the command reads.
                    "<<<" => None,
                    _ => Some("edit"),
                };
                line.part.words.push((sign.to_owned(), Role::Own));
                continue;
            }
            Token::Operator(operator) => {
                redirects = None;
                match operator {
                    "|" | "|&" => line.end_command(true),
                    // A pipe goes on over the end of a line.
                    "\n" | "\r\n" if line.part.piped && line.part.words.is_empty() => {}
                    _ => line.end_pipe(),
                }
                continue;
            }
            Token::Word(word) => composed(word.text),
        };
        let words = &mut line.part.words;
        match redirects.take() {
            // `2>&1` names no file: the sign takes its number.
            Some(sign) if copies_output(sign, &word) => {
                words.pop();
                words.push((format!("{sign}{word}"), Role::Own));
            }
            Some(kind) => {
                let kind = if kind == "read" { kind } else { "edit" };
                line.after.push(Part {
                    words: vec![(kind.to_owned(), Role::Own), (word.clone(), Role::Own)],
                    ..Part::default()
                });
                let role = if kind == "read" {
                    Role::Input
                } else {
                    Role::Output
                };
                words.push((word, role));
            }
            None => match long_option(&word) {
                Some((flag, value)) => {
                    words.push((flag.to_owned(), Role::Own));
                    words.push((value.to_owned(), Role::Own));
                }
                None => words.push((word, Role::Own)),
            },
        }
    }
    line.end_pipe();
    line.parts
}

/// A line's parts as they are read.
#[derive(Default)]
struct Line {
    parts: Vec<Part>,
    /// Whether what a command substitutes and redirects are steps too.
    changes: bool,
    /// The commands of the pipe being read.
    pipe: Vec<Part>,
    part: Part,
    before: Vec<Part>,
    after: Vec<Part>,
}

impl Line {
    /// Takes the commands something in the command being read substitutes.
    /// What that gives is made from the texts they read, so the command
    /// around it has them too.
    fn substitute(&mut self, inner: Vec<Part>) {
        let documents = inner.iter().flat_map(|part| part.documents.iter().cloned());
        self.part.documents.extend(documents);
        self.before.extend(inner);
    }

    /// Ends a command, without the keywords before it.
    fn end_command(&mut self, piped: bool) {
        let next = Part {
            piped,
            ..Part::default()
        };
        let mut ended = std::mem::replace(&mut self.part, next);
        let keywords = ended
            .words()
            .take_while(|word| KEYWORDS.contains(&word.text) && word.role == Role::Own);
        let keywords = keywords.count();
        ended.words.drain(..keywords);
        if !ended.words.is_empty() {
            self.pipe.push(ended);
        }
    }

    /// Ends a pipe. `/dev/null` and its like are no files.
    fn end_pipe(&mut self) {
        self.end_command(false);
        let changes = self.changes;
        let is_file = |part: &Part| !part.words.iter().any(|(word, _)| word.starts_with("/dev/"));
        let before = self.before.drain(..).filter(|_| changes);
        self.parts.extend(before);
        self.parts.append(&mut self.pipe);
        let after = self.after.drain(..).filter(|part| changes && is_file(part));
        self.parts.extend(after);
    }
}

/// A long option and the value joined to it: `--host=db` is `--host` and
/// `db`.
fn long_option(token: &str) -> Option<(&str, &str)> {
    let at = token.find('=')?;
    let (flag, value) = (&token[..at], &token[at + 1..]);
    (flag.len() > "--".len()
        && flag.starts_with("--")
        && !flag.contains(char::is_whitespace)
        && !value.is_empty())
    .then_some((flag, value))
}
