//! A step as words: every step an agent takes reads as one line, whatever
//! the tool, and only the shell's own grammar is known here, never a
//! program.

use super::seen::Seen;
use std::sync::OnceLock;

/// The shell's operators, the longer of two that begin alike first. `<<-`
/// and `<<` open a here-document, whose body is no command.
const OPERATORS: [&str; 26] = [
    "&>>", "<<<", "<<-", "&>", "&&", "||", "|&", ";;", "<<", "<>", "<&", "<(", ">>", ">|", ">&",
    ">(", "&", "|", ";", "\n", "(", ")", "<", ">", "\r\n", "\\\n",
];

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
    parts(Lexer::new(line, false).read(), true)
}

/// The parts of a guard's text, where a placeholder (`<name>`) belongs to
/// its word instead of redirecting anything.
pub(super) fn of_guard(text: &str) -> Result<Vec<Part>, CutOff> {
    let mut lexer = Lexer::new(text, true);
    let tokens = lexer.read();
    match lexer.cut_off {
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

/// A word or an operator of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Operator(&'static str),
}

/// Splits a line as a shell does. Quotes group and are dropped; a backslash
/// keeps the character after it, inside double quotes only a quote or a
/// backslash.
struct Lexer<'a> {
    line: &'a str,
    at: usize,
    placeholders: bool,
    tokens: Vec<Token>,
    word: String,
    /// Whether `word` has quotes, which make even an empty one a word.
    quoted: bool,
    /// The here-documents opened on this line: each one's delimiter, and
    /// whether its lines drop their leading tabs (`<<-`).
    opened: Vec<(String, bool)>,
    cut_off: Option<CutOff>,
}

impl<'a> Lexer<'a> {
    fn new(line: &'a str, placeholders: bool) -> Self {
        Self {
            line,
            at: 0,
            placeholders,
            tokens: Vec::new(),
            word: String::new(),
            quoted: false,
            opened: Vec::new(),
            cut_off: None,
        }
    }

    fn rest(&self) -> &'a str {
        &self.line[self.at..]
    }

    /// Takes the next character, or a placeholder's whole text.
    fn next(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let placeholder = self.placeholders.then(|| placeholder(rest)).flatten();
        let len = placeholder.or_else(|| rest.chars().next().map(char::len_utf8))?;
        self.at += len;
        Some(&rest[..len])
    }

    /// Takes the operator that comes next, if one does.
    fn operator(&mut self) -> Option<&'static str> {
        let rest = self.rest();
        if self.placeholders && placeholder(rest).is_some() {
            return None;
        }
        let mut operators = OPERATORS.into_iter();
        let operator = operators.find(|operator| rest.starts_with(operator))?;
        self.at += operator.len();
        Some(operator)
    }

    fn end_word(&mut self) {
        if std::mem::take(&mut self.quoted) || !self.word.is_empty() {
            let word = std::mem::take(&mut self.word);
            self.tokens.push(Token::Word(word));
        }
    }

    fn read(&mut self) -> Vec<Token> {
        loop {
            if let Some(operator) = self.operator() {
                self.operate(operator);
                continue;
            }
            let Some(next) = self.next() else { break };
            match next {
                " " | "\t" | "\r" => self.end_word(),
                "\\" => match self.next() {
                    Some(kept) => self.word.push_str(kept),
                    None => {
                        self.word.push('\\');
                        self.cut_off = Some(CutOff::Backslash);
                    }
                },
                "'" | "\"" => self.quote(next),
                _ => self.word.push_str(next),
            }
        }
        self.end_word();
        std::mem::take(&mut self.tokens)
    }

    /// Reads on to the quote that closes this one.
    fn quote(&mut self, quote: &str) {
        self.quoted = true;
        loop {
            let Some(next) = self.next() else {
                self.cut_off = Some(CutOff::Quote);
                return;
            };
            if next == quote {
                return;
            }
            if next == "\\" && quote == "\"" {
                let kept = self.next().unwrap_or_default();
                if kept == "\n" {
                    continue;
                }
                if !matches!(kept, "\\" | "\"") {
                    self.word.push('\\');
                }
                self.word.push_str(kept);
            } else {
                self.word.push_str(next);
            }
        }
    }

    fn operate(&mut self, operator: &'static str) {
        match operator {
            // The line goes on, as if it had not ended.
            "\\\n" => return,
            "<<" | "<<-" => {
                self.end_word();
                self.here_document(operator == "<<-");
                return;
            }
            _ => {}
        }
        // The number of what is redirected: the 2 of `2> a.txt`.
        let number = !self.quoted && self.word.chars().all(|c| c.is_ascii_digit());
        if is_redirection(operator) && number {
            self.word.clear();
        }
        self.end_word();
        self.tokens.push(Token::Operator(operator));
        if operator.ends_with('\n') {
            for (delimiter, tabs) in std::mem::take(&mut self.opened) {
                self.at += here_body(self.rest(), &delimiter, tabs);
            }
        }
    }

    /// Notes the here-document whose delimiter comes next.
    fn here_document(&mut self, tabs: bool) {
        let rest = self.rest().trim_start_matches([' ', '\t']);
        self.at = self.line.len() - rest.len();
        let mut inner = Self::new(rest, false);
        let ended = |rest: &str| {
            rest.starts_with(char::is_whitespace)
                || OPERATORS.iter().any(|operator| rest.starts_with(operator))
        };
        while !inner.rest().is_empty() && !ended(inner.rest()) {
            match inner.next() {
                Some(quote @ ("'" | "\"")) => inner.quote(quote),
                Some("\\") | None => {}
                Some(next) => inner.word.push_str(next),
            }
        }
        self.at += inner.at;
        if !inner.word.is_empty() {
            self.opened.push((inner.word, tabs));
        }
    }
}

/// Whether the word after `operator` is a file, a number or a text rather
/// than a command (`<(` runs one).
fn is_redirection(operator: &str) -> bool {
    operator.contains(['<', '>']) && !operator.ends_with('(')
}

/// How long the body of a here-document is that `text` opens with, up to and
/// with the line that is `delimiter` alone; all of `text` when no line is.
fn here_body(text: &str, delimiter: &str, tabs: bool) -> usize {
    let mut len = 0;
    for line in text.split_inclusive('\n') {
        len += line.len();
        let line = line.trim_end_matches(['\n', '\r']);
        let line = if tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        if line == delimiter {
            break;
        }
    }
    len
}

/// The parts of a line, each command's words with its redirections among
/// them and a long option split from its value. With `changes`, the step
/// each redirection amounts to follows its command.
fn parts(tokens: Vec<Token>, changes: bool) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut part = Part::default();
    let mut files: Vec<(&str, String)> = Vec::new();
    // What the next word is to the operator before it: the kind of step on
    // that file, or the number it copies or closes.
    let mut redirects: Option<&'static str> = None;
    for token in tokens {
        let word = match token {
            Token::Operator(operator) if is_redirection(operator) => {
                let sign = if operator.contains('<') { "<" } else { ">" };
                redirects = match operator {
                    "<" => Some("read"),
                    ">&" | "<&" => Some(operator),
                    // The word after it is text the command reads.
                    "<<<" => None,
                    _ => Some("edit"),
                };
                part.words.push((sign.to_owned(), false));
                continue;
            }
            Token::Operator(operator) => {
                // A pipe goes on over the end of a line.
                let waits = part.piped && part.words.is_empty() && operator.ends_with('\n');
                finish(&mut part, &mut files, changes, &mut parts);
                part.piped = waits || matches!(operator, "|" | "|&");
                redirects = None;
                continue;
            }
            Token::Word(word) => word,
        };
        match redirects.take() {
            // `2>&1` names no file: the sign takes its number.
            Some(sign @ (">&" | "<&")) if word.chars().all(|c| c.is_ascii_digit() || c == '-') => {
                part.words.pop();
                part.words.push((format!("{sign}{word}"), false));
            }
            Some(kind) => {
                let kind = if kind == "read" { kind } else { "edit" };
                files.push((kind, word.clone()));
                part.words.push((word, true));
            }
            None => match long_option(&word) {
                Some((flag, value)) => {
                    part.words.push((flag.to_owned(), false));
                    part.words.push((value.to_owned(), false));
                }
                None => part.words.push((word, false)),
            },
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
