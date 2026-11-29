//! A memory's targets (`applies_to`, #326): the uses of a program and the
//! files it is needed at. A `command` target names one use of a program,
//! read by the shell lexer that reads a step, with placeholders (`<name>`,
//! `$VAR`) each standing for one word or one path component; a `path`
//! target names a file, or a folder and everything under it.
//!
//! Reading a target is pure: no folder, file or session. A server checks
//! targets on `record` with no repository at hand, so a path is judged by
//! its shape alone.

use super::index::passages::{WINDOWS_RESERVED, separated};
use super::matcher;
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

/// The most targets one memory names. A memory needed at more uses than
/// this is about what they share, the program or the folder, which one
/// target names; the bound also keeps a memory's targets a handful of
/// lookups at each step.
pub(crate) const MAX_TARGETS: usize = 8;

/// The longest target, in characters. One use of a program fits well
/// within it (`cargo test -p <crate> --features <feature>` is 42); a
/// longer one is a script rather than one use.
pub(crate) const MAX_TARGET_CHARS: usize = 200;

/// Stands for each placeholder while the shell lexer reads a command
/// target: a character from Unicode's private use area, which no command
/// holds, so a placeholder's `<` is never read as a redirection.
const HOLE: char = '\u{E000}';

/// One target, as given and as stored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Target {
    Command(String),
    Path(String),
}

impl Target {
    /// The field the target is given in: `command` or `path`.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Command(_) => "command",
            Self::Path(_) => "path",
        }
    }

    /// The target's text.
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Command(text) | Self::Path(text) => text,
        }
    }
}

/// An accepted target: as stored, and how it was read, the line `record`
/// shows the agent so it sees what will match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TargetRead {
    /// The target as stored: single-spaced, `/` between a path's names,
    /// without what sets the command's environment or wraps it (`sudo`),
    /// and without quoted text, which no step's use depends on.
    pub(crate) target: Target,
    pub(crate) read_as: String,
}

/// Why a target was refused: its place among those given, counted from 0,
/// what was given, and what to write instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) index: usize,
    pub(crate) given: String,
    pub(crate) message: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "applies_to[{}] `{}`: {}",
            self.index, self.given, self.message
        )
    }
}

/// Reads the targets given to `record` or `update`: each one as [`TargetRead`]
/// gives it, sorted and without duplicates by its stored form. The first
/// target refused, or the one past [`MAX_TARGETS`] different ones, refuses
/// the list. Reading a stored list again gives it back as it is, in the
/// same order (`read_all(stored) == stored`), so a merge, an import or an
/// update may read stored targets again.
pub(crate) fn read_all(given: &[Target]) -> Result<Vec<TargetRead>, Refusal> {
    let mut read: Vec<TargetRead> = Vec::with_capacity(given.len());
    let mut seen = HashSet::new();
    for (index, target) in given.iter().enumerate() {
        let one = read_one(target).map_err(|message| Refusal {
            index,
            given: target.text().to_owned(),
            message,
        })?;
        if seen.insert(one.target.clone()) {
            if seen.len() > MAX_TARGETS {
                return Err(Refusal {
                    index,
                    given: target.text().to_owned(),
                    message: format!(
                        "a memory names at most {MAX_TARGETS} different targets; name the \
                         program or folder they share instead (`git`, `src/render/`), or keep \
                         the {MAX_TARGETS} it is needed at most"
                    ),
                });
            }
            read.push(one);
        }
    }
    read.sort_by(|a, b| a.target.cmp(&b.target));
    Ok(read)
}

/// One target read, or what to write instead.
fn read_one(target: &Target) -> Result<TargetRead, String> {
    let text = target.text().trim();
    if text.is_empty() {
        return Err(format!(
            "an empty {} names nothing; leave it out",
            target.kind()
        ));
    }
    if text.chars().count() > MAX_TARGET_CHARS {
        return Err(format!(
            "a target is one use of a program or one path, at most {MAX_TARGET_CHARS} \
             characters; name the command it runs (`cargo test -p <crate>`) or the folder"
        ));
    }
    if text.contains(HOLE) {
        return Err("it holds a character no command or path does; write it as typed".to_owned());
    }
    match target {
        Target::Command(_) => command(text),
        Target::Path(_) => path(text),
    }
}

/// One word of a command target as a step is matched against it: a word
/// as written, a placeholder taking any one word, or a path some of whose
/// names are placeholders, each taking any one name (`None`). A long flag
/// with its value (`--env-file=.env`) is two words, the flag and the value,
/// as a step's is when it is matched against a target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::memory) enum Part {
    Word(String),
    Hole,
    Path(Vec<Option<String>>),
}

/// A command target as a step is matched against it: the program's name,
/// as [`matcher`] names a step's program (`rg` for `C:/tools/rg.exe`), and
/// the words after it in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::memory) struct Use {
    pub(in crate::memory) program: String,
    pub(in crate::memory) parts: Vec<Part>,
}

/// A path target as a step is matched against it: its names, a
/// placeholder's `None`, and whether it is a folder (written with a
/// trailing `/`), which everything under it matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::memory) struct Place {
    pub(in crate::memory) names: Vec<Option<String>>,
    pub(in crate::memory) folder: bool,
}

/// A stored target as a step is matched against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::memory) enum Pattern {
    Use(Use),
    Place(Place),
}

/// A stored target's pattern, or `None` for one no longer read as a
/// target, which then matches no step.
pub(in crate::memory) fn pattern(target: &Target) -> Option<Pattern> {
    let text = target.text().trim();
    match target {
        Target::Command(_) => read_command(text)
            .ok()
            .map(|command| Pattern::Use(command.used)),
        Target::Path(_) => read_path(text).ok().map(|(_, place)| Pattern::Place(place)),
    }
}

/// `text` with each placeholder as [`HOLE`], and the placeholders as
/// written, in order: `<name>`, a letter then letters, digits and
/// `_.-/:` between angle brackets, or `$NAME` and `${NAME}`.
fn holes(text: &str) -> (String, Vec<String>) {
    let mut line = String::with_capacity(text.len());
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let taken = match c {
            '<' => angled(rest),
            '$' => dollar(rest),
            _ => None,
        };
        match taken {
            Some(length) => {
                names.push(rest[..length].to_owned());
                line.push(HOLE);
                rest = &rest[length..];
            }
            None => {
                line.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    (line, names)
}

/// The length of the `<name>` placeholder `text` starts with.
fn angled(text: &str) -> Option<usize> {
    let inner = text.strip_prefix('<')?;
    let end = inner.find('>')?;
    let name = &inner[..end];
    (name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-/:".contains(c)))
    .then_some(end + 2)
}

/// The length of the `$NAME` or `${NAME}` placeholder `text` starts with.
fn dollar(text: &str) -> Option<usize> {
    let inner = text.strip_prefix('$')?;
    let name = |name: &str| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if let Some(braced) = inner.strip_prefix('{') {
        let end = braced.find('}')?;
        return name(&braced[..end]).then_some(end + 3);
    }
    let end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(inner.len());
    name(&inner[..end]).then_some(end + 1)
}

/// What a command target holds outside quotes that makes it more than one
/// use: an operator that chains, pipes or opens a subshell, or a
/// redirection or here-document.
fn operator(line: &str) -> Option<&'static str> {
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '<' | '>') => {
                return Some(
                    "a redirection or here-document is no part of a use; write the command \
                     alone (`git log`, not `git log > log.txt`)",
                );
            }
            (None, ';' | '&' | '|' | '(' | ')' | '`') => {
                return Some(
                    "a target is one command; give each command of a chain, pipe or \
                     subshell its own target",
                );
            }
            _ => {}
        }
    }
    None
}

/// Reads a command target.
fn command(text: &str) -> Result<TargetRead, String> {
    let command = read_command(text)?;
    let read_as = describe_use(&command);
    let stored: Vec<&str> = command
        .words
        .iter()
        .map(|(word, _)| word.as_str())
        .collect();
    Ok(TargetRead {
        target: Target::Command(stored.join(" ")),
        read_as,
    })
}

/// A command target as read: its stored words, each with whether it is a
/// placeholder alone, what was left out of it as written, and its pattern.
struct Command {
    words: Vec<(String, Shape)>,
    left_out: Vec<String>,
    used: Use,
}

/// What a stored word of a command target is, for the line `record` shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Written,
    Placeholder,
    Holding,
}

fn read_command(text: &str) -> Result<Command, String> {
    let (line, names) = holes(text);
    if let Some(message) = operator(&line) {
        return Err(message.to_owned());
    }
    let mut segments = matcher::command_words(&line)
        .into_iter()
        .map(|command| command.words);
    let (Some(words), None) = (segments.next(), segments.next()) else {
        return Err(
            "a target is one command; give each command of a chain its own target".to_owned(),
        );
    };
    let mut names = names.into_iter();
    // The written form of each word, its placeholders as given.
    let mut written = |word: &str| -> String {
        let mut out = String::with_capacity(word.len());
        for c in word.chars() {
            if c == HOLE {
                out.push_str(&names.next().unwrap_or_default());
            } else {
                out.push(c);
            }
        }
        out
    };
    let Some(start) = matcher::program_start(&words) else {
        return Err("it sets variables and runs nothing; write the command it runs".to_owned());
    };
    let mut left_out: Vec<String> = words[..start].iter().map(|word| written(word)).collect();
    let program = separated(&words[start]).into_owned();
    if program.contains(HOLE) {
        return Err(
            "a placeholder can't stand for the program; write the program's name \
             (`git <subcommand>` names no use, `git push` does)"
                .to_owned(),
        );
    }
    if program.starts_with('-') {
        return Err("write the program first, then its flags".to_owned());
    }
    let mut stored = vec![(quoted(&program)?, Shape::Written)];
    let mut parts = Vec::new();
    for word in &words[start + 1..] {
        if word.contains(char::is_whitespace) {
            // Quoted text, such as a commit message: no step's use of the
            // program depends on it.
            left_out.push(format!("\"{}\"", written(word)));
            continue;
        }
        let word = separated(word).into_owned();
        parts.extend(read_word(&word)?);
        let shown = written(&word);
        stored.push(if word.chars().eq([HOLE]) {
            (shown, Shape::Placeholder)
        } else if word.contains(HOLE) {
            (shown, Shape::Holding)
        } else {
            (quoted(&shown)?, Shape::Written)
        });
    }
    Ok(Command {
        words: stored,
        left_out,
        used: Use {
            program: matcher::program_name(&program),
            parts,
        },
    })
}

/// One word of a command target as [`Part`]s.
fn read_word(word: &str) -> Result<Vec<Part>, String> {
    if let Some((flag, value)) = long_flag(word) {
        let mut parts = vec![Part::Word(flag.to_owned())];
        parts.extend(read_word(value)?);
        return Ok(parts);
    }
    if !word.contains(HOLE) {
        return Ok(vec![Part::Word(word.to_owned())]);
    }
    if word == HOLE.to_string() {
        return Ok(vec![Part::Hole]);
    }
    if word.contains('/') {
        let names: Option<Vec<Option<String>>> = word
            .split('/')
            .map(|name| match name {
                _ if !name.contains(HOLE) => Some(Some(name.to_owned())),
                _ if name.chars().eq([HOLE]) => Some(None),
                _ => None,
            })
            .collect();
        if let Some(names) = names {
            return Ok(vec![Part::Path(names)]);
        }
    }
    Err(inside_word())
}

/// A long flag with its value in one word (`--env-file=.env`), as the flag
/// and the value.
pub(in crate::memory) fn long_flag(word: &str) -> Option<(&str, &str)> {
    let (flag, value) = word.split_once('=')?;
    let name = flag.strip_prefix("--")?;
    (!name.is_empty() && !value.is_empty()).then_some((flag, value))
}

fn inside_word() -> String {
    "a placeholder stands for one whole word, one whole path name (`<dir>/gen`) or a long \
     flag's whole value (`--out=<dir>`); for a name with a part that varies, name the \
     folder or the command instead"
        .to_owned()
}

/// `word` as it is stored, quoted when the lexer would otherwise read it
/// as more than one word or as an operator, so the stored form reads back
/// the same.
fn quoted(word: &str) -> Result<String, String> {
    let special = |c: char| c.is_whitespace() || "'\";&|()<>`".contains(c);
    if !word.contains(special) {
        return Ok(word.to_owned());
    }
    if !word.contains('\'') {
        return Ok(format!("'{word}'"));
    }
    if !word.contains('"') {
        return Ok(format!("\"{word}\""));
    }
    Err("it holds a word with both kinds of quote; write that word without one of them".to_owned())
}

/// The line `record` shows for a command target.
fn describe_use(command: &Command) -> String {
    let mut words = command.words.iter();
    let program = words.next().map_or("", |(word, _)| word.as_str());
    let mut read = if command.used.parts.is_empty() {
        format!("every command that runs `{program}`")
    } else {
        let rest: Vec<String> = words
            .map(|(word, shape)| match shape {
                Shape::Placeholder => format!("any one word for `{word}`"),
                Shape::Holding if long_flag(word).is_some() => {
                    format!("`{word}`, any one word for its value")
                }
                Shape::Holding => format!("`{word}`, each placeholder standing for one name"),
                Shape::Written => format!("`{word}`"),
            })
            .collect();
        let flag = command
            .words
            .iter()
            .any(|(word, _)| long_flag(word).is_some());
        format!(
            "a command that runs `{program}` with {} in this order{}",
            rest.join(", "),
            if flag {
                ", a long flag and its value written with `=` or apart"
            } else {
                ""
            }
        )
    };
    if !command.left_out.is_empty() {
        let shown: Vec<String> = command
            .left_out
            .iter()
            .map(|word| format!("`{word}`"))
            .collect();
        read.push_str(&format!("; left out: {}", shown.join(", ")));
    }
    read
}

/// Reads a path target.
fn path(text: &str) -> Result<TargetRead, String> {
    let (stored, place) = read_path(text)?;
    let read_as = match (place.folder, place.names.iter().any(Option::is_none)) {
        (true, false) => format!("`{stored}` and every file under it"),
        (true, true) => {
            format!("`{stored}` and every file under it, each placeholder standing for one name")
        }
        (false, holes) => {
            let mut read = format!("the file `{stored}`");
            if holes {
                read.push_str(", each placeholder standing for one name");
            }
            if place
                .names
                .last()
                .and_then(Option::as_ref)
                .is_some_and(|name| !name.contains('.'))
            {
                read.push_str(&format!(
                    "; for the folder and everything under it, write `{stored}/`"
                ));
            }
            read
        }
    };
    Ok(TargetRead {
        target: Target::Path(stored),
        read_as,
    })
}

/// A path target's stored form and its pattern.
fn read_path(text: &str) -> Result<(String, Place), String> {
    let (line, written) = holes(text);
    if line.contains(WINDOWS_RESERVED) {
        return Err(
            "a path holds none of `<`, `>`, `\"`, `|`, `?` and `*`; name the file or \
                    folder it is (`src/render/`)"
                .to_owned(),
        );
    }
    let line = line.replace('\\', "/");
    let drive = line.as_bytes().get(1) == Some(&b':')
        && line.starts_with(|c: char| c.is_ascii_alphabetic());
    if line.starts_with('/') || drive {
        return Err(
            "write the path from the repository's root (`src/render/`), not from \
                    the root of the disk"
                .to_owned(),
        );
    }
    if line.starts_with('~') {
        return Err(
            "write the path from the repository's root (`src/render/`), not from \
                    the home folder"
                .to_owned(),
        );
    }
    let folder = line.ends_with('/');
    let names: Vec<&str> = line
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect();
    if names.contains(&"..") {
        return Err(
            "a target stays inside the repository; write the path from its root, \
                    without `..`"
                .to_owned(),
        );
    }
    if names.is_empty() {
        return Err(
            "the repository's root is every file; name the folder or file the \
                    memory is needed at, or leave applies_to empty for a memory about the \
                    whole project"
                .to_owned(),
        );
    }
    let mut written = written.into_iter();
    let mut place = Place {
        names: Vec::with_capacity(names.len()),
        folder,
    };
    let mut stored = Vec::with_capacity(names.len());
    for name in names {
        if !name.contains(HOLE) {
            place.names.push(Some(name.to_owned()));
            stored.push(name.to_owned());
        } else if name.chars().eq([HOLE]) {
            place.names.push(None);
            stored.push(written.next().unwrap_or_default());
        } else {
            return Err(inside_word());
        }
    }
    let mut stored = stored.join("/");
    if folder {
        stored.push('/');
    }
    Ok((stored, place))
}

/// A step's command, one segment of its line, as a target is matched
/// against it: its program's name and the words after it, quoted text left
/// out and a long flag with its value as two words, as a target's are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StepUse {
    pub(crate) program: String,
    pub(crate) words: Vec<String>,
}

/// The use one segment's words make of a program, or `None` for a segment
/// that runs nothing.
pub(in crate::memory) fn step_use(words: &[String]) -> Option<StepUse> {
    let start = matcher::program_start(words)?;
    let mut after = Vec::with_capacity(words.len() - start);
    for word in &words[start + 1..] {
        if word.contains(char::is_whitespace) {
            continue;
        }
        match long_flag(word) {
            Some((flag, value)) => after.extend([flag.to_owned(), value.to_owned()]),
            None => after.push(word.clone()),
        }
    }
    Some(StepUse {
        program: matcher::program_name(&words[start]),
        words: after,
    })
}

/// Whether `word` is the word that says what a program is run for, its
/// subcommand, when it is the first after the program's flags: a word that
/// starts with a letter and is no path and no `name=value`.
fn subcommand_like(word: &str) -> bool {
    matcher::word_argument(word) && !word.contains('/')
}

/// `word` without a leading `./`, so `./x.sh` and `x.sh` are one name.
fn bare(word: &str) -> &str {
    let mut word = word;
    while let Some(rest) = word.strip_prefix("./") {
        word = rest;
    }
    word
}

/// Whether one word of a step is what part `part` of a target asks for: the
/// same word, any one word that is no flag for a placeholder, or a path with
/// the same names, any one name for a placeholder's.
fn takes(part: &Part, word: &str) -> bool {
    match part {
        Part::Word(written) => bare(written) == bare(word),
        Part::Hole => !word.is_empty() && !word.starts_with('-'),
        Part::Path(names) => {
            let given: Vec<&str> = bare(word).split('/').collect();
            let wanted: Vec<&Option<String>> = names
                .iter()
                .skip_while(|name| name.as_deref() == Some("."))
                .collect();
            given.len() == wanted.len()
                && given
                    .iter()
                    .zip(wanted)
                    .all(|(given, wanted)| match wanted {
                        Some(name) => name == given,
                        None => !given.is_empty(),
                    })
        }
    }
}

/// Whether the step's use holds the target's: the same program, and the
/// target's words in order. A placeholder takes the step's word right
/// after the one before it; other words may have words between them. The
/// target's subcommand, its first word that says what the program is run
/// for, is the step's: the step's first such word that no placeholder of
/// the target's flags took. A target of the program and flags alone holds
/// them before the step's subcommand. A program alone is every use.
pub(in crate::memory) fn contains(target: &Use, step: &StepUse) -> bool {
    if target.program != step.program {
        return false;
    }
    let sub = target
        .parts
        .iter()
        .position(|part| matches!(part, Part::Word(word) if subcommand_like(word)));
    let (flags, rest) = target.parts.split_at(sub.unwrap_or(target.parts.len()));
    let mut taken = vec![false; step.words.len()];
    let Some(mut at) = in_order(flags, &step.words, 0, &mut taken) else {
        return false;
    };
    let step_sub = (0..step.words.len()).find(|&i| !taken[i] && subcommand_like(&step.words[i]));
    let Some((wanted, rest)) = rest.split_first() else {
        // The flags alone: before the step's subcommand.
        let last = taken.iter().rposition(|&t| t);
        return match (last, step_sub) {
            (Some(last), Some(sub)) => last < sub,
            _ => true,
        };
    };
    let Some(sub) = step_sub else {
        return false;
    };
    if !takes(wanted, &step.words[sub]) || sub < at {
        return false;
    }
    at = sub + 1;
    in_order(rest, &step.words, at, &mut taken).is_some()
}

/// Matches `parts` against `words` from `from` in order, marking each word
/// taken; where the match ends, or `None`.
fn in_order(parts: &[Part], words: &[String], from: usize, taken: &mut [bool]) -> Option<usize> {
    let mut at = from;
    for part in parts {
        if matches!(part, Part::Hole) {
            let word = words.get(at)?;
            if !takes(part, word) {
                return None;
            }
            taken[at] = true;
            at += 1;
        } else {
            let found = (at..words.len()).find(|&i| takes(part, &words[i]))?;
            taken[found] = true;
            at = found + 1;
        }
    }
    Some(at)
}

/// A path a step touches, as a memory's path target is matched against it:
/// the tree it is in, and its names from that tree's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StepPath {
    pub(crate) base: Base,
    pub(crate) names: Vec<String>,
}

/// The tree a step's path is in, which tells the path targets it may be
/// on: a path target names a path from the root of a project's checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    /// In no repository: no path target is on it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the hook tells a folder in no repository apart once it walks each step's path to its checkout root (#326's step scope)"
        )
    )]
    Outside,
    /// In a repository whose project key is not known yet: only a global
    /// memory's path targets may be on it.
    Unresolved,
    /// In a checkout of the project with this key: its memories' path
    /// targets and global ones.
    Project(String),
}

impl StepPath {
    /// `path` as written, split into its names without `.` and empty ones,
    /// in `base`.
    pub(crate) fn written(path: &str, base: Base) -> Self {
        Self {
            base,
            names: path
                .split('/')
                .filter(|name| !name.is_empty() && *name != ".")
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// Whether a step on `path` is on what `place`, a path target of a memory
/// of `project` (`None` for a global memory), names: the file, or the
/// folder or anything under it, in a tree it may be on ([`Base`]).
pub(in crate::memory) fn under(place: &Place, project: Option<&str>, path: &StepPath) -> bool {
    let in_tree = match &path.base {
        Base::Outside => false,
        Base::Unresolved => project.is_none(),
        Base::Project(key) => project.is_none_or(|wanted| wanted == key),
    };
    if !in_tree {
        return false;
    }
    let given = &path.names;
    let fits = |count: usize| {
        given
            .iter()
            .zip(&place.names)
            .take(count)
            .all(|(given, wanted)| wanted.as_deref().is_none_or(|wanted| wanted == given))
    };
    if place.folder {
        given.len() >= place.names.len() && fits(place.names.len())
    } else {
        given.len() == place.names.len() && fits(given.len())
    }
}

/// Starts each anchor the keyword index holds for a memory's targets: a
/// private-use character no text holds. Each such anchor also holds a tab,
/// which splits every step and every text into words, so no step's anchor
/// and no search's is ever one.
const KEYED: char = '\u{E001}';

/// The anchor every memory with targets holds once: the matcher looks it
/// up to tell which memories a command or a file reaches only through
/// their targets.
pub(in crate::memory) fn targeted() -> String {
    // A tab rather than a mark such as `*`, which an anchor trims: no word
    // of a step or a text holds a tab, so none equals this.
    format!("{KEYED}\t")
}

/// The start of the anchors of the command targets of the program named
/// `program` ([`matcher::program_name`]): a step looks up its programs by
/// it.
pub(in crate::memory) fn command_key(program: &str) -> String {
    format!("{KEYED}c {program}\t")
}

/// The start of the anchors of the path targets whose first name is
/// `first`, or of those that start with a placeholder for `""`.
pub(in crate::memory) fn path_key(first: &str) -> String {
    format!("{KEYED}p {first}\t")
}

/// The anchors of a memory's stored targets for slot 0, as the keyword
/// index holds them: [`targeted`], and each target under its program's or
/// first name's key with its stored text, which [`from_anchor`] reads back
/// once [`delivered`] places it. None for a memory without one, or whose
/// targets no longer read as targets.
pub(in crate::memory) fn anchors(targets: &[Target]) -> Vec<String> {
    let keyed: Vec<String> = targets
        .iter()
        .filter_map(|target| {
            let key = match pattern(target)? {
                Pattern::Use(used) => command_key(&used.program),
                Pattern::Place(place) => path_key(place.names.first()?.as_deref().unwrap_or("")),
            };
            Some(format!("{key}{}", target.text()))
        })
        .collect();
    if keyed.is_empty() {
        return keyed;
    }
    std::iter::once(targeted()).chain(keyed).collect()
}

/// Stands for the project of a global memory's path target in the
/// delivery index ([`delivered`]): no project key is `*`.
const ANY_PROJECT: &str = "*";

/// The anchor `anchor` of [`anchors`] is in the delivery index of a memory
/// of `project` (`None` for a global memory): a path target's with the
/// project after its first name's key, [`ANY_PROJECT`] for a global
/// memory's, so a step is matched only with the targets of its own
/// project's tree. Any other anchor as it is.
///
/// The project is joined in when the delivery index is built, from the
/// memory's row as it is then, never stored in the keyword index: its
/// triggers index a memory again when its text or targets change, not its
/// scope or project, so a stored project would outlive a move.
pub(in crate::memory) fn delivered<'a>(anchor: &'a str, project: Option<&str>) -> Cow<'a, str> {
    let Some((first, stored)) = anchor
        .strip_prefix(KEYED)
        .and_then(|rest| rest.strip_prefix("p "))
        .and_then(|rest| rest.split_once('\t'))
    else {
        return Cow::Borrowed(anchor);
    };
    let project = project.unwrap_or(ANY_PROJECT);
    Cow::Owned(format!("{KEYED}p {first}\t{project}\t{stored}"))
}

/// The start of every path target's anchor, which [`delivered`] changes.
pub(in crate::memory) fn path_anchor_start() -> String {
    format!("{KEYED}p ")
}

/// A target as the delivery index holds it ([`delivered`]): for a path
/// target, the project of its memory, `None` for a global memory's.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::memory) struct Keyed {
    pub(in crate::memory) target: Target,
    pub(in crate::memory) project: Option<String>,
}

/// The target an anchor of the delivery index holds ([`delivered`]); none
/// for a path target's anchor without its project.
pub(in crate::memory) fn from_anchor(anchor: &str) -> Option<Keyed> {
    let rest = anchor.strip_prefix(KEYED)?;
    let (kind, keyed) = rest.split_at_checked(1)?;
    let (_, text) = keyed.split_once('\t')?;
    match kind {
        "c" => Some(Keyed {
            target: Target::Command(text.to_owned()),
            project: None,
        }),
        "p" => {
            let (project, text) = text.split_once('\t')?;
            Some(Keyed {
                target: Target::Path(text.to_owned()),
                project: (project != ANY_PROJECT).then(|| project.to_owned()),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_target(text: &str) -> Result<TargetRead, String> {
        read_one(&Target::Command(text.to_owned()))
    }

    fn path_target(text: &str) -> Result<TargetRead, String> {
        read_one(&Target::Path(text.to_owned()))
    }

    fn word(text: &str) -> Part {
        Part::Word(text.to_owned())
    }

    fn use_of(target: &str) -> Use {
        match pattern(&Target::Command(target.to_owned())) {
            Some(Pattern::Use(used)) => used,
            other => panic!("{target}: {other:?}"),
        }
    }

    fn step(line: &str) -> StepUse {
        let words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        step_use(&words).unwrap_or_else(|| panic!("{line}"))
    }

    /// Each rule of command containment, with the cases #326's brief names.
    #[test]
    fn a_command_target_holds_where_one_command_holds_its_words_in_order() {
        for (target, line, holds) in [
            ("git", "git status", true),
            ("git", "git.exe log -1", true),
            ("git", "gitk", false),
            ("git push", "git push origin main", true),
            ("git push", "git -C . push origin", true),
            ("git push", "git log push", false),
            ("git push", "git status", false),
            ("git push origin", "git push --force origin main", true),
            ("git push origin", "git push main origin", true),
            ("git push origin", "git push main", false),
            ("git -C <folder> show", "git -C ~/a show HEAD", true),
            ("git -C <folder> show", "git -C archive show HEAD", true),
            ("git -C <folder> show", "git -C x log show", false),
            ("git -C <folder> show", "git -C -v show", false),
            ("git -C <folder> show", "git log --oneline -1", false),
            ("git worktree add", "git worktree add --lock ../wt", true),
            ("git worktree add", "git worktree remove /tmp/wt", false),
            ("bun --hot", "bun --hot run dev", true),
            ("bun --hot", "bun --watch --hot run dev", true),
            ("bun --hot", "bun run --hot dev", false),
            ("bun --hot", "bun --hot", true),
            (
                "bun --env-file <path> run",
                "bun --env-file=.env.deploy run deploy",
                true,
            ),
            (
                "bun --env-file=<path> run",
                "bun --env-file .env.deploy run deploy",
                true,
            ),
            (
                "bun --env-file=.env.deploy",
                "bun --env-file .env.local run x",
                false,
            ),
            (
                "cargo test -p <crate>",
                "cargo test -p user-memory --lib",
                true,
            ),
            (
                "cargo test -p <crate>",
                "cargo test --lib -p user-memory",
                true,
            ),
            ("cargo test -p <crate>", "cargo test -p", false),
            ("ls <dir>/gen", "ls out/gen", true),
            ("ls <dir>/gen", "ls ./out/gen", true),
            ("ls <dir>/gen", "ls out/x/gen", false),
            ("./scripts/deploy.sh", "scripts/deploy.sh --stage", true),
            ("sudo apt install", "apt install jq", true),
        ] {
            assert_eq!(
                contains(&use_of(target), &step(line)),
                holds,
                "{target} at {line}"
            );
        }
    }

    #[test]
    fn a_path_target_holds_at_the_file_or_under_the_folder() {
        let place = |target: &str| match pattern(&Target::Path(target.to_owned())) {
            Some(Pattern::Place(place)) => place,
            other => panic!("{target}: {other:?}"),
        };
        for (target, path, holds) in [
            ("src/render/", "src/render/tiles.rs", true),
            ("src/render/", "src/render/deep/a.rs", true),
            ("src/render/", "src/render", true),
            ("src/render/", "src/renderer/a.rs", false),
            ("src/render/", "src/parser.rs", false),
            ("src/render/tiles.rs", "src/render/tiles.rs", true),
            ("src/render/tiles.rs", "./src/render/tiles.rs", true),
            ("src/render/tiles.rs", "src/render/tiles.rs.bak", false),
            ("src/render/tiles.rs", "src/render/", false),
            ("crates/<crate>/Cargo.toml", "crates/store/Cargo.toml", true),
            ("crates/<crate>/Cargo.toml", "crates/a/b/Cargo.toml", false),
            ("<crate>/src/", "store/src/lib.rs", true),
        ] {
            let at = StepPath::written(path, Base::Unresolved);
            assert_eq!(
                under(&place(target), None, &at),
                holds,
                "{target} at {path}"
            );
        }
        // A project memory's target is in its project's tree alone, a
        // global one's in any repository's, and no target outside one.
        let target = place("src/render/");
        let project = |key: &str| Base::Project(key.to_owned());
        for (memory, base, holds) in [
            (Some("p"), project("p"), true),
            (Some("p"), project("q"), false),
            (Some("p"), Base::Unresolved, false),
            (Some("p"), Base::Outside, false),
            (None, project("q"), true),
            (None, Base::Unresolved, true),
            (None, Base::Outside, false),
        ] {
            let at = StepPath::written("src/render/a.rs", base.clone());
            assert_eq!(under(&target, memory, &at), holds, "{memory:?} at {base:?}");
        }
    }

    /// Each target is one anchor, read back as it was stored, under its
    /// program's or first name's key, with the mark every targeted
    /// memory holds.
    #[test]
    fn a_memorys_targets_are_anchors_read_back_as_stored() {
        let targets = [
            Target::Command("C:/tools/rg.exe -U".to_owned()),
            Target::Command("git -C <folder> show".to_owned()),
            Target::Path("src/render/".to_owned()),
            Target::Path("<crate>/src/".to_owned()),
        ];
        let held = anchors(&targets);
        assert_eq!(held[0], targeted());
        assert!(held[1].starts_with(&command_key("rg")), "{:?}", held[1]);
        assert!(held[2].starts_with(&command_key("git")), "{:?}", held[2]);
        assert!(held[3].starts_with(&path_key("src")), "{:?}", held[3]);
        assert!(held[4].starts_with(&path_key("")), "{:?}", held[4]);
        for project in [None, Some("github.com/example/app")] {
            let back: Vec<Keyed> = held[1..]
                .iter()
                .filter_map(|a| from_anchor(&delivered(a, project)))
                .collect();
            let want: Vec<Keyed> = targets
                .iter()
                .map(|target| Keyed {
                    target: target.clone(),
                    project: matches!(target, Target::Path(_))
                        .then_some(project)
                        .flatten()
                        .map(str::to_owned),
                })
                .collect();
            assert_eq!(back, want, "{project:?}");
        }
        // A command's anchor, the mark and a path's anchor before its
        // project is joined in are kept as they are, or refused.
        assert_eq!(delivered(&held[1], Some("x")), held[1]);
        assert_eq!(delivered(&held[0], Some("x")), held[0]);
        assert_eq!(
            from_anchor(&held[3]),
            None,
            "a path anchor holds its project"
        );
        assert!(
            held[3].starts_with(&path_anchor_start()) && !held[1].starts_with(&path_anchor_start())
        );
        assert!(anchors(&[]).is_empty(), "no mark without a target");
        assert_eq!(from_anchor("git push"), None);
        assert!(
            !crate::memory::index::passages::anchors("`git push` and src/render/")
                .iter()
                .any(|a| a.starts_with(KEYED)),
            "no text gives a target's anchor"
        );
    }

    /// Each command target accepted: its stored form and its pattern.
    #[test]
    fn a_command_target_is_read_as_its_program_and_words() {
        for (given, stored, program, parts) in [
            ("git", "git", "git", vec![]),
            ("  git   push  ", "git push", "git", vec![word("push")]),
            (
                "git -C <folder> show",
                "git -C <folder> show",
                "git",
                vec![word("-C"), Part::Hole, word("show")],
            ),
            (
                "cargo test -p $CRATE",
                "cargo test -p $CRATE",
                "cargo",
                vec![word("test"), word("-p"), Part::Hole],
            ),
            (
                "bun --env-file=<path> run deploy",
                "bun --env-file=<path> run deploy",
                "bun",
                vec![word("--env-file"), Part::Hole, word("run"), word("deploy")],
            ),
            (
                "bun --env-file=.env.deploy",
                "bun --env-file=.env.deploy",
                "bun",
                vec![word("--env-file"), word(".env.deploy")],
            ),
            (
                "ls <dir>/gen",
                "ls <dir>/gen",
                "ls",
                vec![Part::Path(vec![None, Some("gen".to_owned())])],
            ),
            (
                "RUST_LOG=debug sudo cargo test",
                "cargo test",
                "cargo",
                vec![word("test")],
            ),
            (
                "git commit -m \"fix the parser\"",
                "git commit -m",
                "git",
                vec![word("commit"), word("-m")],
            ),
            (
                r"C:\tools\rg.exe -U",
                "C:/tools/rg.exe -U",
                "rg",
                vec![word("-U")],
            ),
            (
                r".\scripts\deploy.sh --stage",
                "./scripts/deploy.sh --stage",
                "deploy.sh",
                vec![word("--stage")],
            ),
            (
                "rg 'a;b' src",
                "rg 'a;b' src",
                "rg",
                vec![word("a;b"), word("src")],
            ),
            (
                "git log --format=%h",
                "git log --format=%h",
                "git",
                vec![word("log"), word("--format"), word("%h")],
            ),
        ] {
            let read = command_target(given).unwrap_or_else(|e| panic!("{given}: {e}"));
            assert_eq!(read.target, Target::Command(stored.to_owned()), "{given}");
            let expected = Pattern::Use(Use {
                program: program.to_owned(),
                parts,
            });
            assert_eq!(pattern(&read.target), Some(expected), "{given}");
        }
    }

    /// Each refusal names what to write instead.
    #[test]
    fn a_command_target_that_is_not_one_use_is_refused_with_what_to_write() {
        for (given, says) in [
            ("", "leave it out"),
            ("   ", "leave it out"),
            ("git push && git tag", "its own target"),
            ("git log | head", "its own target"),
            ("git push; git tag", "its own target"),
            ("(cd src && make)", "its own target"),
            ("echo $(date)", "its own target"),
            ("git log > log.txt", "write the command alone"),
            ("cat <<EOF", "write the command alone"),
            ("<tool> --version", "can't stand for the program"),
            ("$EDITOR notes.md", "can't stand for the program"),
            ("cp memories-<date>.sqlite3 out", "one whole word"),
            ("git tag v<version>", "one whole word"),
            ("RUST_LOG=debug", "runs nothing"),
            ("sudo -u build make", "program first"),
        ] {
            let refused = command_target(given).expect_err(given);
            assert!(refused.contains(says), "{given}: {refused}");
        }
        let long = format!("cargo test {}", "x".repeat(MAX_TARGET_CHARS));
        assert!(
            command_target(&long)
                .expect_err("long")
                .contains("at most 200")
        );
        let longest = format!("cargo {}", "x".repeat(MAX_TARGET_CHARS - "cargo ".len()));
        assert!(
            command_target(&longest).is_ok(),
            "{MAX_TARGET_CHARS} characters fit"
        );
    }

    #[test]
    fn a_path_target_is_read_from_the_repository_root() {
        for (given, stored, names, folder) in [
            ("src/render/", "src/render/", vec!["src", "render"], true),
            (
                "./src//render/tiles.rs",
                "src/render/tiles.rs",
                vec!["src", "render", "tiles.rs"],
                false,
            ),
            (r"src\render\", "src/render/", vec!["src", "render"], true),
            ("justfile", "justfile", vec!["justfile"], false),
        ] {
            let read = path_target(given).unwrap_or_else(|e| panic!("{given}: {e}"));
            assert_eq!(read.target, Target::Path(stored.to_owned()), "{given}");
            let expected = Place {
                names: names.into_iter().map(|n| Some(n.to_owned())).collect(),
                folder,
            };
            assert_eq!(
                pattern(&read.target),
                Some(Pattern::Place(expected)),
                "{given}"
            );
        }
        let held = path_target("crates/<crate>/Cargo.toml").expect("a placeholder name");
        assert_eq!(
            pattern(&held.target),
            Some(Pattern::Place(Place {
                names: vec![
                    Some("crates".to_owned()),
                    None,
                    Some("Cargo.toml".to_owned())
                ],
                folder: false,
            }))
        );
        assert!(
            path_target("src/render")
                .expect("a file")
                .read_as
                .contains("write `src/render/`"),
            "a name with no extension may be meant as a folder"
        );
        for (given, says) in [
            ("", "leave it out"),
            (".", "repository's root is every file"),
            ("./", "repository's root is every file"),
            ("/", "root of the disk"),
            ("/etc/hosts", "root of the disk"),
            (r"C:\Users\dev\proj\src", "root of the disk"),
            ("~/notes.md", "home folder"),
            ("../other/src", "without `..`"),
            ("src/../../x", "without `..`"),
            ("src/*.rs", "none of"),
            ("logs/run-<date>.txt", "one whole word"),
        ] {
            let refused = path_target(given).expect_err(given);
            assert!(refused.contains(says), "{given}: {refused}");
        }
    }

    /// The line `record` shows says what will match.
    #[test]
    fn a_read_says_how_the_target_matches() {
        let read = |text: &str| command_target(text).expect(text).read_as;
        assert_eq!(read("git"), "every command that runs `git`");
        let flagged = read("git -C <folder> show");
        assert!(
            flagged.contains("`git` with `-C`, any one word for `<folder>`, `show`"),
            "{flagged}"
        );
        let left = read("RUST_LOG=1 cargo test -m \"a b\"");
        assert!(
            left.ends_with("; left out: `RUST_LOG=1`, `\"a b\"`"),
            "{left}"
        );
        assert_eq!(
            path_target("src/render/").expect("folder").read_as,
            "`src/render/` and every file under it"
        );
        assert_eq!(
            path_target("src/main.rs").expect("file").read_as,
            "the file `src/main.rs`"
        );
    }

    /// `read_all(stored) == stored`: merge, import and update read stored
    /// targets again.
    #[test]
    fn reading_stored_targets_again_gives_them_back_in_order() {
        let commands = [
            "git -C <folder> show",
            "RUST_LOG=debug sudo cargo test -p $CRATE",
            "git commit -m \"a message\"",
            r"C:\tools\rg.exe -U",
            "rg 'a;b' src",
            "rg \"it's\" src",
            "bun --env-file=<path> run deploy",
            "ls <dir>/gen",
        ]
        .map(|text| Target::Command(text.to_owned()));
        let paths = ["./src//render/", r"crates\<crate>\Cargo.toml", "justfile"]
            .map(|text| Target::Path(text.to_owned()));
        for given in [
            &commands[..],
            &paths[..],
            &[commands[0].clone(), paths[0].clone()],
        ] {
            let read = read_all(given).expect("all accepted");
            let stored: Vec<Target> = read.iter().map(|r| r.target.clone()).collect();
            let mut sorted = stored.clone();
            sorted.sort();
            assert_eq!(stored, sorted, "sorted");
            let again: Vec<Target> = read_all(&stored)
                .expect("stored targets read again")
                .into_iter()
                .map(|r| r.target)
                .collect();
            assert_eq!(again, stored, "the same targets in the same order");
        }
    }

    #[test]
    fn duplicates_are_one_target_and_the_ninth_different_one_is_refused() {
        let commands = |texts: &[&str]| -> Vec<Target> {
            texts
                .iter()
                .map(|t| Target::Command((*t).to_owned()))
                .collect()
        };
        let read = read_all(&commands(&["git push", "git  push", "sudo git push"])).expect("one");
        assert_eq!(read.len(), 1);
        assert_eq!(read_all(&[]), Ok(vec![]));
        let eight: Vec<String> = (0..MAX_TARGETS).map(|n| format!("tool{n}")).collect();
        let mut texts: Vec<&str> = eight.iter().map(String::as_str).collect();
        texts.push("tool0");
        assert_eq!(
            read_all(&commands(&texts)).expect("eight").len(),
            MAX_TARGETS
        );
        texts.push("tool8");
        let refused = read_all(&commands(&texts)).expect_err("nine");
        assert_eq!(
            (refused.index, refused.given.as_str()),
            (MAX_TARGETS + 1, "tool8")
        );
        assert!(refused.message.contains("at most 8"), "{refused}");
        let bad = read_all(&commands(&["git push", "a | b"])).expect_err("a pipe");
        assert_eq!(
            bad.to_string(),
            format!("applies_to[1] `a | b`: {}", bad.message)
        );
    }
}
