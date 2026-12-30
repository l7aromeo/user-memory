//! A step as words: every step an agent takes reads as one line, whatever
//! the tool, and only the shell's own grammar is known here, never a
//! program.

use super::seen::Seen;
use icu_properties::props::{EnumeratedProperty, LineBreak};
use std::ops::Range;
use std::sync::OnceLock;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::{UnicodeNormalization, is_nfc};

/// The shell's operators, the longer of two that begin alike first. `<<-`
/// and `<<` open a here-document, whose body is text its command reads.
const OPERATORS: [&str; 25] = [
    "&>>", "<<<", "<<-", "&>", "&&", "||", "|&", ";;", "<<", "<>", "<&", "<(", ">>", ">|", ">&",
    ">(", "&", "|", ";", "\n", "(", ")", "<", ">", "\r\n",
];

/// The shell's own words before a command, as in `if git push; then`.
const KEYWORDS: [&str; 11] = [
    "!", "{", "}", "if", "then", "elif", "else", "while", "until", "do", "time",
];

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

/// Whether a word that ends in `edge` goes on in `next`, its neighbour in
/// the text, on either side. Where one of them is written without spaces
/// that can't be told, and it is taken to end: an allowed example corrects
/// what is found too widely.
pub(super) fn goes_on(edge: Option<char>, next: Option<char>) -> bool {
    next.is_some_and(|next| {
        is_joined(next) || in_word(next) && !is_unspaced(next) && !edge.is_some_and(is_unspaced)
    })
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

/// A word or an operator of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Operator(&'static str),
    /// The commands a word before or after it is made of: `$(…)`, backticks
    /// and `<(…)`.
    Substitution(Vec<Token>),
    /// The body of a here-document.
    Document(String),
}

/// How many substitutions deep a line is read. People nest two or three; a
/// deeper one is text, so that no line can use up the stack.
const MAX_NESTING: usize = 16;

/// Stands in a command's words for what a substitution outside quotes gives.
const GIVEN: char = '$';

/// Splits a line as a shell does. Quotes group and are dropped; inside
/// double quotes a backslash keeps only a quote or a backslash.
struct Lexer<'a> {
    line: &'a str,
    at: usize,
    placeholders: bool,
    tokens: Vec<Token>,
    word: String,
    /// Whether `word` has quotes, which make even an empty one a word.
    quoted: bool,
    /// The here-documents opened on this line.
    opened: Vec<HereDocument>,
    /// Where the bodies of here-documents were, so that the text of a
    /// substitution in quotes leaves them out.
    bodies: Vec<Range<usize>>,
    /// What ends the substitution it reads; a whole line when nothing does.
    closed_by: Option<&'static str>,
    /// Up to where no `))` ends any arithmetic, once looked for.
    no_arithmetic_before: usize,
    /// How many subshells deep it is.
    depth: usize,
    /// How many substitutions deep it is.
    nesting: usize,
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
            bodies: Vec::new(),
            closed_by: None,
            no_arithmetic_before: 0,
            depth: 0,
            nesting: 0,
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

    /// Whether the next character opens a word of a step.
    fn opens_word(&self) -> bool {
        self.word.is_empty() && !self.quoted && !self.placeholders
    }

    fn end_word(&mut self) {
        if std::mem::take(&mut self.quoted) || !self.word.is_empty() {
            let word = std::mem::take(&mut self.word);
            self.tokens.push(Token::Word(composed(word)));
        }
    }

    fn read(&mut self) -> Vec<Token> {
        loop {
            if self.goes_on() || self.arithmetic() {
                continue;
            }
            if self.substitutes(&["$(", "`", "<(", ">("]) {
                self.word.push(GIVEN);
                continue;
            }
            if let Some(operator) = self.operator() {
                match operator {
                    ")" if self.depth == 0 && self.closed_by == Some(operator) => break,
                    ")" => self.depth = self.depth.saturating_sub(1),
                    "(" => self.depth += 1,
                    _ => {}
                }
                self.operate(operator);
                continue;
            }
            let Some(next) = self.next() else { break };
            match next {
                "`" if self.closed_by == Some(next) => break,
                " " | "\t" | "\r" => self.end_word(),
                // A comment runs to the end of its line. A shell takes
                // `#general` for one too, but there it is a name: other
                // tools' steps read as lines as well.
                "#" if self.opens_word()
                    && !self.rest().starts_with(|c: char| !c.is_whitespace()) =>
                {
                    let line = self.rest().split('\n').next().unwrap_or_default();
                    self.at += line.len();
                }
                "\\" => self.backslash(),
                "'" | "\"" => self.quote(next),
                // `$'…'` has escapes of its own, and `$"…"` is `"…"`.
                "$" if !self.placeholders && self.rest().starts_with('\'') => {
                    self.at += "'".len();
                    self.escaped_quote();
                }
                "$" if !self.placeholders && self.rest().starts_with('"') => {}
                _ => self.word.push_str(next),
            }
        }
        self.end_word();
        std::mem::take(&mut self.tokens)
    }

    /// Reads the substitution that opens here with one of `opened_by`, and
    /// says whether one does. A guard's own text has none: it is one step.
    fn substitutes(&mut self, opened_by: &[&'static str]) -> bool {
        let rest = self.rest();
        let mut opened_by = opened_by.iter();
        let opened = opened_by.find(|opened| rest.starts_with(**opened));
        let nests = !self.placeholders && self.nesting < MAX_NESTING;
        let Some(opened) = opened.filter(|_| nests) else {
            return false;
        };
        let closed_by = if *opened == "`" { "`" } else { ")" };
        // The backtick that closes this one opens none, and one that nothing
        // closes is PowerShell's escape, as in "done`n".
        let backtick = *opened == "`";
        if backtick && (self.closed_by == Some("`") || !rest[1..].contains('`')) {
            return false;
        }
        let from = self.at + opened.len();
        let mut inner = Self::new(&self.line[from..], false);
        inner.closed_by = Some(closed_by);
        inner.nesting = self.nesting + 1;
        let tokens = inner.read();
        self.tokens.push(Token::Substitution(tokens));
        self.at = from + inner.at;
        let bodies = inner.bodies.into_iter();
        self.bodies
            .extend(bodies.map(|body| from + body.start..from + body.end));
        true
    }

    /// Takes the end of a line that goes on, as if it had not ended: after a
    /// backslash, or PowerShell's backtick, except where that closes a
    /// substitution.
    fn goes_on(&mut self) -> bool {
        let rest = self.rest();
        let marked = rest.strip_prefix('\\').or_else(|| {
            let backtick = rest.strip_prefix('`');
            backtick.filter(|_| self.closed_by != Some("`"))
        });
        let line_end = marked.and_then(|end| {
            let mut ends = ["\n", "\r\n"].into_iter();
            ends.find(|line_end| end.starts_with(line_end))
        });
        let Some(line_end) = line_end else {
            return false;
        };
        self.at += 1 + line_end.len();
        true
    }

    /// Takes the arithmetic that comes next, `$((…))` or `((…))`, as a part
    /// of the word: nothing in it is a command or a redirection.
    fn arithmetic(&mut self) -> bool {
        let rest = self.rest();
        let opened = rest.strip_prefix('$').unwrap_or(rest);
        if self.placeholders || !opened.starts_with("((") {
            return false;
        }
        if self.at < self.no_arithmetic_before {
            return false;
        }
        let line = rest.lines().next().unwrap_or(rest);
        let Some(end) = line.find("))") else {
            self.no_arithmetic_before = self.at + line.len();
            return false;
        };
        let end = end + "))".len();
        self.word.push_str(&rest[..end]);
        self.at += end;
        true
    }

    /// The text from `start` on that has been read, without the bodies of
    /// its here-documents.
    fn source(&self, start: usize) -> String {
        let mut source = String::new();
        let mut from = start;
        for body in self.bodies.iter().filter(|body| body.start >= start) {
            source.push_str(&self.line[from..body.start]);
            from = body.end;
        }
        source.push_str(&self.line[from..self.at]);
        source
    }

    /// Takes a backslash outside quotes. It keeps what the shell would
    /// otherwise act on as a plain character. Before any other it stays: a
    /// shell drops it there, but in `.\\notes.txt` it parts the names of a
    /// Windows path.
    fn backslash(&mut self) {
        let acts = |c: char| c.is_whitespace() || "'\"\\`$#();<>|&".contains(c);
        // The end of a Windows path, not a space in its last name.
        let ends_path = |c: char| c.is_whitespace() && self.word.contains('\\');
        match self.rest().chars().next() {
            Some(c) if acts(c) && !ends_path(c) => {
                let kept = self.next().unwrap_or_default();
                self.word.push_str(kept);
            }
            Some(_) => self.word.push('\\'),
            None => {
                self.word.push('\\');
                self.cut_off = Some(CutOff::Backslash);
            }
        }
    }

    /// Reads on to the quote that closes this one.
    fn quote(&mut self, quote: &str) {
        self.quoted = true;
        loop {
            let start = self.at;
            // It runs all the same, and the text keeps it as written.
            if quote == "\"" && self.substitutes(&["$(", "`"]) {
                let source = self.source(start);
                self.word.push_str(&source);
                continue;
            }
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

    /// Reads on to the end of `$'…'`, where a backslash escapes whatever
    /// follows it, a quote too. An escape that stands for white space parts
    /// words in the text as that does; any other stays as written.
    fn escaped_quote(&mut self) {
        self.quoted = true;
        while let Some(next) = self.next() {
            match next {
                "'" => return,
                "\\" => match self.next().unwrap_or_default() {
                    "n" => self.word.push('\n'),
                    "r" => self.word.push('\r'),
                    "t" => self.word.push('\t'),
                    kept @ ("'" | "\"" | "\\" | "?") => self.word.push_str(kept),
                    other => {
                        self.word.push('\\');
                        self.word.push_str(other);
                    }
                },
                _ => self.word.push_str(next),
            }
        }
        self.cut_off = Some(CutOff::Quote);
    }

    fn operate(&mut self, operator: &'static str) {
        match operator {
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
            for document in std::mem::take(&mut self.opened) {
                self.read_document(document);
            }
        }
    }

    /// Reads the body of a here-document, which starts here.
    fn read_document(&mut self, document: HereDocument) {
        let start = self.at;
        let (body, len) = document.body(self.rest());
        self.at += len;
        self.bodies.push(start..self.at);
        self.tokens[document.token] = Token::Document(composed(body.to_owned()));
        // A shell runs what it substitutes, unless the delimiter is quoted.
        if document.substitutes && body.contains(['$', '`']) {
            let mut inner = Self::new(body, false);
            inner.nesting = self.nesting;
            loop {
                if !inner.substitutes(&["$(", "`"]) {
                    match inner.next() {
                        Some("\\") => _ = inner.next(),
                        Some(_) => {}
                        None => break,
                    }
                }
            }
            self.tokens.append(&mut inner.tokens);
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
        let delimiter = &rest[..inner.at];
        self.at += inner.at;
        if !inner.word.is_empty() {
            self.opened.push(HereDocument {
                substitutes: !delimiter.contains(['\'', '"', '\\']),
                delimiter: inner.word,
                tabs,
                token: self.tokens.len(),
            });
            // Its place among the words of its command.
            self.tokens.push(Token::Document(String::new()));
        }
    }
}

/// Whether the word after `operator` is a file, a number or a text rather
/// than a command (`<(` runs one).
fn is_redirection(operator: &str) -> bool {
    operator.contains(['<', '>']) && !operator.ends_with('(')
}

/// A here-document a line opens: `<<EOF`, `<<'EOF'` or `<<-EOF`.
struct HereDocument {
    delimiter: String,
    /// Whether its lines drop their leading tabs (`<<-`).
    tabs: bool,
    /// Whether what its body substitutes runs.
    substitutes: bool,
    /// Which token its body is.
    token: usize,
}

impl HereDocument {
    /// The body that `text` opens with, and how long it is with the line
    /// that ends it, the delimiter alone; all of `text` when no line does.
    fn body<'a>(&self, text: &'a str) -> (&'a str, usize) {
        let mut len = 0;
        for line in text.split_inclusive('\n') {
            let start = len;
            len += line.len();
            let line = line.trim_end_matches(['\n', '\r']);
            let line = if self.tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if line == self.delimiter {
                return (&text[..start], len);
            }
        }
        (text, len)
    }
}

/// The parts of a line, each command's words with its redirections among
/// them and a long option split from its value. With `changes`, what a pipe
/// substitutes comes before it, since that runs first, and the steps its
/// redirections amount to after it.
fn parts(tokens: Vec<Token>, changes: bool) -> Vec<Part> {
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
                let inner = parts(tokens, changes);
                // What it gives is made from the texts it reads, so the
                // command around it has them too.
                let documents = inner.iter().flat_map(|part| part.documents.iter().cloned());
                line.part.documents.extend(documents);
                line.before.extend(inner);
                continue;
            }
            Token::Document(body) => {
                if !body.is_empty() {
                    line.part.documents.push(body);
                }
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
            Token::Word(word) => word,
        };
        let words = &mut line.part.words;
        match redirects.take() {
            // `2>&1` names no file: the sign takes its number.
            Some(sign @ (">&" | "<&")) if word.chars().all(|c| c.is_ascii_digit() || c == '-') => {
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
