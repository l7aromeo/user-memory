//! A step as words: every step an agent takes reads as one line, whatever
//! the tool, and only the shell's own grammar is known here, never a
//! program.

use super::seen::Seen;
use std::sync::OnceLock;

/// The characters that end a word outside quotes and stand for an operator:
/// a chain, a pipe, a subshell or a redirection.
const OPERATORS: &str = "();<>|&\n";

/// The shell's own words before a command, as in `if git push; then`.
const KEYWORDS: [&str; 11] = [
    "!", "{", "}", "if", "then", "elif", "else", "while", "until", "do", "time",
];

/// A word of a step or of a guard, without its quotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Word<'a> {
    pub(crate) text: &'a str,
    /// Whether a redirection names it: the `a.txt` of `> a.txt`.
    pub(crate) file: bool,
}

impl<'a> Word<'a> {
    pub(super) fn plain(text: &'a str) -> Self {
        Self { text, file: false }
    }

    /// Whether it is an option or a redirection's sign, which may stand
    /// anywhere in a step.
    pub(super) fn is_flag(self) -> bool {
        !self.file && is_flag(self.text)
    }
}

/// See [`Word::is_flag`].
pub(super) fn is_flag(text: &str) -> bool {
    matches!(text, "<" | ">") || text.len() > 1 && text.starts_with('-')
}

/// One command of a line, or the step a redirection amounts to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Part {
    words: Vec<(String, bool)>,
    /// What a guard's words are looked up in first, made when one is.
    seen: OnceLock<Seen>,
    /// Whether a pipe feeds it.
    pub(crate) piped: bool,
}

impl Part {
    pub(crate) fn words(&self) -> impl ExactSizeIterator<Item = Word<'_>> {
        self.words
            .iter()
            .map(|(text, file)| Word { text, file: *file })
    }

    /// Whether it may have a word with all of `runs` ([`Seen`]).
    pub(super) fn may_have(&self, runs: &[usize]) -> bool {
        runs.is_empty() || {
            let seen = self.seen.get_or_init(|| Seen::of(self.words()));
            seen.may_have(runs)
        }
    }
}

/// How a line was cut off: a quote nothing closes, or a backslash with
/// nothing after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CutOff {
    Quote,
    Backslash,
}

/// The parts of a step. A redirection is also the step it amounts to:
/// `> a.txt` is `edit a.txt`, and `< a.txt` is `read a.txt`. A quote nothing
/// closes runs to the end of the line, so such a step still gets a verdict.
pub(super) fn of_step(line: &str) -> Vec<Part> {
    let line = without_here_documents(line).replace("\\\n", " ");
    parts(lex(&line, false).0, true)
}

/// The parts of a guard's text, where a placeholder (`<name>`) belongs to
/// its word instead of redirecting anything.
pub(super) fn of_guard(text: &str) -> Result<Vec<Part>, CutOff> {
    let (tokens, cut_off) = lex(text, true);
    match cut_off {
        Some(cut_off) => Err(cut_off),
        None => Ok(parts(tokens, false)),
    }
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

/// Whether `c` is a letter, a digit or `_`: what a word is made of.
pub(super) fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words and operators of a line. Quotes group and are dropped; a
/// backslash keeps the character after it, inside double quotes only a
/// quote or a backslash.
fn lex(line: &str, placeholders: bool) -> (Vec<String>, Option<CutOff>) {
    let mut tokens = Vec::new();
    let mut word = String::new();
    // An empty pair of quotes is a word too.
    let mut quoted = false;
    let mut cut_off = None;
    let mut at = 0;
    // The character at `at`, or a placeholder's whole text.
    let unit = |at: usize| {
        let rest = &line[at..];
        let len = if placeholders {
            placeholder(rest)
        } else {
            None
        };
        len.or_else(|| rest.chars().next().map(char::len_utf8))
            .map(|len| &rest[..len])
    };
    while let Some(next) = unit(at) {
        at += next.len();
        match next {
            " " | "\t" | "\r" => end(&mut word, &mut quoted, &mut tokens),
            "\\" => match unit(at) {
                Some(kept) => {
                    word.push_str(kept);
                    at += kept.len();
                }
                None => {
                    word.push('\\');
                    cut_off = Some(CutOff::Backslash);
                }
            },
            "'" | "\"" => {
                quoted = true;
                loop {
                    let Some(inner) = unit(at) else {
                        cut_off = Some(CutOff::Quote);
                        break;
                    };
                    at += inner.len();
                    if inner == next {
                        break;
                    }
                    if inner == "\\" && next == "\"" {
                        let Some(kept) = unit(at) else {
                            word.push('\\');
                            continue;
                        };
                        at += kept.len();
                        if !matches!(kept, "\\" | "\"") {
                            word.push('\\');
                        }
                        word.push_str(kept);
                    } else {
                        word.push_str(inner);
                    }
                }
            }
            _ if OPERATORS.contains(next) => {
                end(&mut word, &mut quoted, &mut tokens);
                let mut operator = next.to_owned();
                while let Some(more) = unit(at).filter(|more| OPERATORS.contains(more)) {
                    operator.push_str(more);
                    at += more.len();
                }
                tokens.push(operator);
            }
            _ => word.push_str(next),
        }
    }
    end(&mut word, &mut quoted, &mut tokens);
    (tokens, cut_off)
}

/// Ends the word being read, if there is one.
fn end(word: &mut String, quoted: &mut bool, tokens: &mut Vec<String>) {
    if std::mem::take(quoted) || !word.is_empty() {
        tokens.push(std::mem::take(word));
    }
}

/// The parts of a line, each command's words with its redirections among
/// them and a long option split from its value. With `changes`, the step
/// each redirection amounts to follows its command.
fn parts(tokens: Vec<String>, changes: bool) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut part = Part::default();
    let mut files: Vec<(&str, String)> = Vec::new();
    // What the next word is the file of: a step's first word, or `text` for
    // a here-document.
    let mut redirects: Option<&str> = None;
    for token in tokens {
        let operator = !token.is_empty() && token.chars().all(|c| OPERATORS.contains(c));
        if operator && (!token.contains(['<', '>']) || token.contains(['(', ')'])) {
            finish(&mut part, &mut files, changes, &mut parts);
            part.piped = token.trim_matches('\n') == "|";
            redirects = None;
        } else if operator && !token.contains('&') {
            redirects = Some(match token.as_str() {
                ">" | ">>" => "edit",
                "<" => "read",
                _ => "text",
            });
            let sign = token.chars().take(1).collect();
            part.words.push((sign, false));
        } else if let Some(kind) = redirects.take() {
            if kind != "text" {
                files.push((kind, token.clone()));
            }
            part.words.push((token, true));
        } else if let Some((flag, value)) = long_option(&token) {
            part.words.push((flag.to_owned(), false));
            part.words.push((value.to_owned(), false));
        } else {
            part.words.push((token, false));
        }
    }
    finish(&mut part, &mut files, changes, &mut parts);
    parts
}

/// Ends a command: drops the keywords before it, and adds what its
/// redirections read and change. `/dev/null` and its like are no files.
fn finish(part: &mut Part, files: &mut Vec<(&str, String)>, changes: bool, parts: &mut Vec<Part>) {
    let mut ended = std::mem::take(part);
    let keywords = ended
        .words()
        .take_while(|word| KEYWORDS.contains(&word.text) && !word.file);
    let keywords = keywords.count();
    ended.words.drain(..keywords);
    if !ended.words.is_empty() {
        parts.push(ended);
    }
    for (kind, path) in files.drain(..) {
        if changes && !path.starts_with("/dev/") {
            parts.push(Part {
                words: vec![(kind.to_owned(), false), (path, false)],
                ..Part::default()
            });
        }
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

/// The line without the bodies of its here-documents, which are text a
/// command reads.
fn without_here_documents(line: &str) -> String {
    let mut kept = String::with_capacity(line.len());
    let mut at = 0;
    while let Some(found) = line[at..].find("<<") {
        kept.push_str(&line[at..at + found]);
        at += found;
        if let Some((rest, after)) = here_document(line, at) {
            kept.push_str(rest);
            kept.push('\n');
            at = after;
        } else {
            kept.push('<');
            at += 1;
        }
    }
    kept.push_str(&line[at..]);
    kept
}

/// What follows the delimiter of the here-document opened at `at` on its
/// line, and where the line goes on after the body.
fn here_document(line: &str, at: usize) -> Option<(&str, usize)> {
    let opened = &line[at + "<<".len()..];
    let opened = opened.strip_prefix('-').unwrap_or(opened).trim_start();
    let quote = opened.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let opened = &opened[quote.map_or(0, char::len_utf8)..];
    let len = opened.find(|c| !in_word(c)).unwrap_or(opened.len());
    let (delimiter, rest) = opened.split_at(len);
    if delimiter.is_empty() {
        return None;
    }
    let rest = match quote {
        Some(quote) => rest.strip_prefix(quote)?,
        None => rest,
    };
    let (rest, body) = rest.split_once('\n')?;
    let start = line.len() - body.len();
    let mut from = 0;
    while let Some(line_end) = body[from..].find('\n') {
        let next = &body[from + line_end..];
        let text = next.trim_start();
        from = body.len() - text.len();
        if let Some(after) = text.strip_prefix(delimiter)
            && after.chars().next().is_none_or(char::is_whitespace)
        {
            return Some((rest, start + body.len() - after.len()));
        }
    }
    Some((rest, line.len()))
}
