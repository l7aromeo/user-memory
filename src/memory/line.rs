//! A shell line as its words and operators: the one place that knows the
//! shell's grammar. What a step of the user's work is made of
//! ([`super::matcher`]) and what a guard holds ([`super::guard`]) both read
//! lines through it, so the two never disagree on where a command ends.
//!
//! Also compiled by the delivery benchmark's binary (`user-memory-bench`,
//! evals/delivery/entry.rs) and by `tests/guards.rs`, each through a
//! `#[path]` mirror of `src/memory`: use only std here.

use std::ops::Range;

/// The shell's operators, the longer of two that begin alike first. `<<-`
/// and `<<` open a here-document, whose body is text its command reads.
const OPERATORS: [&str; 25] = [
    "&>>", "<<<", "<<-", "&>", "&&", "||", "|&", ";;", "<<", "<>", "<&", "<(", ">>", ">|", ">&",
    ">(", "&", "|", ";", "\n", "(", ")", "<", ">", "\r\n",
];

/// The shell's own words before a command, as in `if git push; then`.
pub(crate) const KEYWORDS: [&str; 11] = [
    "!", "{", "}", "if", "then", "elif", "else", "while", "until", "do", "time",
];

/// How many substitutions deep a line is read. People nest two or three; a
/// deeper one is text, so that no line can use up the stack.
const MAX_NESTING: usize = 16;

/// Stands in a word for what a substitution outside quotes gives.
const GIVEN: char = '$';

/// A word or an operator of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Word(Word),
    /// One of the shell's operators ([`is_redirection`] tells which name a
    /// file), a line's end among them.
    Operator(&'static str),
    /// The commands a word before or after it is made of: `$(…)`, backticks
    /// and `<(…)`.
    Substitution(Vec<Token>),
    /// A here-document, among the words of the command that reads it.
    Document(Document),
}

/// A word of a line, without its quotes. An empty one was written in quotes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Word {
    /// Its text, with [`GIVEN`] for a substitution; one inside quotes stays
    /// as written.
    pub(crate) text: String,
    /// Where in the line it is: from the first character it keeps to the
    /// end of the last, in one piece more for each substitution in it.
    pub(crate) pieces: Vec<Range<usize>>,
}

/// The body of a here-document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Document {
    /// Where in the line it is, without the line that ends it.
    pub(crate) body: Range<usize>,
    /// What it substitutes, which runs unless its delimiter is quoted.
    pub(crate) substitutions: Vec<Token>,
}

/// How a line was cut off: a quote nothing closes, or a backslash with
/// nothing after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CutOff {
    Quote,
    Backslash,
}

/// Reads a command line. A quote nothing closes runs to the end of it, and
/// so does a here-document nothing ends.
pub(crate) fn read(line: &str) -> Vec<Token> {
    Lexer::new(line, 0, None).read()
}

/// Reads a line that shows how a command looks rather than one to run: it
/// has no comment, substitution or arithmetic, and the text whose length
/// `placeholder` gives is a part of its word whatever it holds.
pub(crate) fn read_pattern(
    line: &str,
    placeholder: fn(&str) -> Option<usize>,
) -> Result<Vec<Token>, CutOff> {
    let mut lexer = Lexer::new(line, 0, Some(placeholder));
    let tokens = lexer.read();
    lexer.cut_off.map_or(Ok(tokens), Err)
}

/// Whether the word after `operator` is a file, a number or a text rather
/// than a command (`<(` runs one).
pub(crate) fn is_redirection(operator: &str) -> bool {
    operator.contains(['<', '>']) && !operator.ends_with('(')
}

/// Whether `word` after `operator` is the number of an output it copies or
/// closes, as in `2>&1`, and so names no file.
pub(crate) fn copies_output(operator: &str, word: &str) -> bool {
    matches!(operator, ">&" | "<&") && word.chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// Splits a line as a shell does. Quotes group and are dropped; inside
/// double quotes a backslash keeps only a quote or a backslash.
struct Lexer<'a> {
    line: &'a str,
    at: usize,
    /// Where `line` starts in the whole one.
    base: usize,
    /// See [`read_pattern`].
    placeholder: Option<fn(&str) -> Option<usize>>,
    tokens: Vec<Token>,
    word: Word,
    /// Whether `word` has quotes, which make even an empty one a word.
    quoted: bool,
    /// Whether what `word` keeps next starts a piece of its own.
    parted: bool,
    /// Whether the command so far has only [`KEYWORDS`].
    opening: bool,
    /// Whether it reads a `[[ … ]]` test, where `<` and `>` compare.
    in_test: bool,
    /// The here-documents opened on this line.
    opened: Vec<HereDocument>,
    /// Where here-documents were, each with the line that ends it, so that
    /// the text of a substitution in quotes leaves them out.
    bodies: Vec<Range<usize>>,
    /// What ends the substitution it reads; a whole line when nothing does.
    closed_by: Option<&'static str>,
    /// Up to where no arithmetic starts, once looked for.
    no_arithmetic_before: usize,
    /// How many subshells deep it is.
    depth: usize,
    /// How many substitutions deep it is.
    nesting: usize,
    cut_off: Option<CutOff>,
}

impl<'a> Lexer<'a> {
    fn new(line: &'a str, base: usize, placeholder: Option<fn(&str) -> Option<usize>>) -> Self {
        Self {
            line,
            at: 0,
            base,
            placeholder,
            tokens: Vec::new(),
            word: Word::default(),
            quoted: false,
            parted: true,
            opening: true,
            in_test: false,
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

    /// Whether it reads a line that runs ([`read`]).
    fn runs(&self) -> bool {
        self.placeholder.is_none()
    }

    /// The length of the placeholder that comes next, if one does.
    fn placeholder(&self) -> Option<usize> {
        self.placeholder.and_then(|length| length(self.rest()))
    }

    /// Takes the next character, or a placeholder's whole text.
    fn next(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let len = self
            .placeholder()
            .or_else(|| rest.chars().next().map(char::len_utf8))?;
        self.at += len;
        Some(&rest[..len])
    }

    /// Adds `text` to the word, which the line has from `from` to here.
    fn keep(&mut self, from: usize, text: &str) {
        self.word.text.push_str(text);
        let end = self.base + self.at;
        match self.word.pieces.last_mut().filter(|_| !self.parted) {
            Some(piece) => piece.end = end,
            None => self.word.pieces.push(self.base + from..end),
        }
        self.parted = false;
    }

    /// Takes the operator that comes next, if one does.
    fn operator(&mut self) -> Option<&'static str> {
        let rest = self.rest();
        if self.placeholder().is_some() {
            return None;
        }
        let mut operators = OPERATORS.into_iter();
        let operator = operators.find(|operator| rest.starts_with(operator))?;
        if self.in_test && is_redirection(operator) {
            return None;
        }
        self.at += operator.len();
        Some(operator)
    }

    /// Whether the next character opens a word of a line that runs.
    fn opens_word(&self) -> bool {
        self.word.text.is_empty() && !self.quoted && self.runs()
    }

    fn end_word(&mut self) {
        let quoted = std::mem::take(&mut self.quoted);
        self.parted = true;
        if !quoted && self.word.text.is_empty() {
            return;
        }
        let word = std::mem::take(&mut self.word);
        if !quoted && self.opening && word.text == "[[" {
            self.in_test = true;
        } else if !quoted && word.text == "]]" {
            self.in_test = false;
        }
        self.opening &= !quoted && KEYWORDS.contains(&word.text.as_str());
        self.tokens.push(Token::Word(word));
    }

    fn read(&mut self) -> Vec<Token> {
        loop {
            if self.goes_on() || self.arithmetic() {
                continue;
            }
            if self.substitutes(&["$(", "`", "<(", ">("]) {
                self.word.text.push(GIVEN);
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
            let from = self.at;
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
                "$" if self.runs() && self.rest().starts_with('\'') => {
                    self.at += "'".len();
                    self.escaped_quote();
                }
                "$" if self.runs() && self.rest().starts_with('"') => {}
                _ => self.keep(from, next),
            }
        }
        self.end_word();
        std::mem::take(&mut self.tokens)
    }

    /// Reads the substitution that opens here with one of `opened_by`, and
    /// says whether one does.
    fn substitutes(&mut self, opened_by: &[&'static str]) -> bool {
        let rest = self.rest();
        let mut opened_by = opened_by.iter();
        let opened = opened_by.find(|opened| rest.starts_with(**opened));
        let nests = self.runs() && self.nesting < MAX_NESTING;
        let Some(opened) = opened.filter(|_| nests) else {
            return false;
        };
        // The backtick that closes this one opens none, and one that nothing
        // closes is PowerShell's escape, as in "done`n".
        let backtick = *opened == "`";
        if backtick && (self.closed_by == Some("`") || !rest[1..].contains('`')) {
            return false;
        }
        let from = self.at + opened.len();
        let mut inner = Self::new(&self.line[from..], self.base + from, None);
        inner.closed_by = Some(if backtick { "`" } else { ")" });
        inner.nesting = self.nesting + 1;
        let tokens = inner.read();
        self.tokens.push(Token::Substitution(tokens));
        self.at = from + inner.at;
        self.parted = true;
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
    /// of the word: nothing in it is a command or a redirection but what it
    /// substitutes.
    fn arithmetic(&mut self) -> bool {
        let rest = self.rest();
        let opened = rest.strip_prefix('$').unwrap_or(rest);
        if !self.runs() || !opened.starts_with("((") || self.at < self.no_arithmetic_before {
            return false;
        }
        let from = self.at;
        let end = match arithmetic_end(rest) {
            Ok(end) => from + end,
            Err(looked) => {
                self.no_arithmetic_before = from + looked;
                return false;
            }
        };
        self.at += rest.len() - opened.len() + "((".len();
        while self.at < end {
            if !self.substitutes(&["$(", "`"]) {
                self.next();
            }
        }
        let text = self.source(from);
        self.word.text.push_str(&text);
        self.parted = true;
        true
    }

    /// The text from `start` on that has been read, without its
    /// here-documents.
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
    /// shell drops it there, but in `.\notes.txt` it parts the names of a
    /// Windows path.
    fn backslash(&mut self) {
        let acts = |c: char| c.is_whitespace() || "'\"\\`$#();<>|&".contains(c);
        let from = self.at - "\\".len();
        if self.shares(from) {
            return;
        }
        // The end of a Windows path, not a space in its last name.
        let in_path = self.word.text.contains('\\');
        match self.rest().chars().next() {
            Some(c) if acts(c) && !(in_path && c.is_whitespace()) => {
                let kept = self.next().unwrap_or_default();
                self.keep(from, kept);
            }
            Some(_) => self.keep(from, "\\"),
            None => {
                self.keep(from, "\\");
                self.cut_off = Some(CutOff::Backslash);
            }
        }
    }

    /// Takes the two backslashes a word starts with when it is a folder
    /// Windows shares, `\\host\folder`; the first is just before here.
    fn shares(&mut self, from: usize) -> bool {
        let in_name = |c: char| c.is_alphanumeric() || "-_.".contains(c);
        let host = self.rest().strip_prefix('\\').unwrap_or_default();
        let folder = host.trim_start_matches(in_name);
        let shares =
            self.word.text.is_empty() && folder.len() < host.len() && folder.starts_with('\\');
        if shares {
            self.at += "\\".len();
            self.keep(from, "\\\\");
        }
        shares
    }

    /// Reads on to the quote that closes this one.
    fn quote(&mut self, quote: &str) {
        self.quoted = true;
        loop {
            let from = self.at;
            // It runs all the same, and the text keeps it as written.
            if quote == "\"" && self.substitutes(&["$(", "`"]) {
                let source = self.source(from);
                self.word.text.push_str(&source);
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
                if self.shares(from) {
                    continue;
                }
                let kept = self.next().unwrap_or_default();
                if kept == "\n" {
                    continue;
                }
                if !matches!(kept, "\\" | "\"") {
                    self.keep(from, "\\");
                }
                self.keep(from, kept);
            } else {
                self.keep(from, next);
            }
        }
    }

    /// Reads on to the end of `$'…'`, where a backslash escapes whatever
    /// follows it, a quote too. An escape that stands for white space parts
    /// words in the text as that does; any other stays as written.
    fn escaped_quote(&mut self) {
        self.quoted = true;
        loop {
            let from = self.at;
            let Some(next) = self.next() else {
                self.cut_off = Some(CutOff::Quote);
                return;
            };
            match next {
                "'" => return,
                "\\" => match self.next().unwrap_or_default() {
                    "n" => self.keep(from, "\n"),
                    "r" => self.keep(from, "\r"),
                    "t" => self.keep(from, "\t"),
                    kept @ ("'" | "\"" | "\\" | "?") => self.keep(from, kept),
                    other => {
                        self.keep(from, "\\");
                        self.keep(from, other);
                    }
                },
                _ => self.keep(from, next),
            }
        }
    }

    fn operate(&mut self, operator: &'static str) {
        if matches!(operator, "<<" | "<<-") {
            self.end_word();
            self.here_document(operator == "<<-");
            return;
        }
        // The number of what is redirected: the 2 of `2> a.txt`.
        let number = !self.quoted && self.word.text.chars().all(|c| c.is_ascii_digit());
        if is_redirection(operator) && number {
            self.word = Word::default();
        }
        self.end_word();
        self.tokens.push(Token::Operator(operator));
        if !is_redirection(operator) {
            self.opening = true;
        }
        let line_ends = operator.ends_with('\n');
        self.in_test &= !line_ends && !operator.starts_with(';');
        if line_ends {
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
        let mut substitutions = Vec::new();
        if document.substitutes && body.contains(['$', '`']) {
            let mut inner = Self::new(body, self.base + start, None);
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
            substitutions = inner.tokens;
        }
        let start = self.base + start;
        self.tokens[document.token] = Token::Document(Document {
            body: start..start + body.len(),
            substitutions,
        });
    }

    /// Notes the here-document whose delimiter comes next.
    fn here_document(&mut self, tabs: bool) {
        let rest = self.rest().trim_start_matches([' ', '\t']);
        self.at = self.line.len() - rest.len();
        let mut inner = Self::new(rest, 0, None);
        let ended = |rest: &str| {
            rest.starts_with(char::is_whitespace)
                || OPERATORS.iter().any(|operator| rest.starts_with(operator))
        };
        while !inner.rest().is_empty() && !ended(inner.rest()) {
            match inner.next() {
                Some(quote @ ("'" | "\"")) => inner.quote(quote),
                Some("\\") | None => {}
                Some(next) => inner.word.text.push_str(next),
            }
        }
        let delimiter = &rest[..inner.at];
        self.at += inner.at;
        if !inner.word.text.is_empty() {
            self.opened.push(HereDocument {
                substitutes: !delimiter.contains(['\'', '"', '\\']),
                delimiter: inner.word.text,
                tabs,
                token: self.tokens.len(),
            });
            // Its place among the words of its command.
            self.tokens.push(Token::Document(Document::default()));
        }
    }
}

/// How long the arithmetic is that `text` opens with, or how far it was
/// looked for. `((` may also open two subshells, as in `((a); b)`: then the
/// `)` of the second has none right after it.
fn arithmetic_end(text: &str) -> Result<usize, usize> {
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '\n' => return Err(at),
            '(' => depth += 1,
            ')' if depth == 2 => {
                let closes = text[at + 1..].starts_with(')');
                return if closes { Ok(at + "))".len()) } else { Err(at) };
            }
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Err(text.len())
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
