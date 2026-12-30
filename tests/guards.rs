//! The guards of a memory's rule (#371), on made-up rules: nine rounds of
//! rules that people of many kinds could have, the guards written for them
//! by models that saw only the rules, and steps that break or keep to each
//! rule (`tests/fixtures/guards/`).
//!
//! - `rules/<round>.json`: each rule, the tools its user's agent has, and
//!   the steps. A step that is a list is a sequence, judged at its last one.
//! - `written/<round>-<writer>.json`: one writer's guards, one entry a line,
//!   with the reading its examples settle and its verdict on each step of
//!   its rule, `1` held and `0` not. Round 3 corrected guards of round 1,
//!   and round 6 wrote for the rules of rounds 4 and 5.
//! - `cases.json`: entries that each need one thing of the matcher.
//!
//! The program has no library, so the module is compiled here from its own
//! files.

#[path = "../src/memory"]
mod memory {
    pub mod guard;
    pub mod line;
}

use memory::guard::{self, Entry, Given, Kind, Reading, Settled, Step};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/guards")
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> T {
    serde_json::from_str(&fs::read_to_string(path).unwrap())
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The entry in a fixture's object, which holds its verdicts beside it.
fn entry_of(written: &Value) -> Entry {
    let fields = ["step", "unless", "after", "holds", "passes"];
    let fields = fields.iter().filter_map(|&field| {
        let value = written.get(field)?;
        Some((field.to_owned(), value.clone()))
    });
    serde_json::from_value(Value::Object(fields.collect())).unwrap()
}

/// A step of a rule: one line, or a sequence.
#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum Taken {
    One(String),
    Sequence(Vec<String>),
}

impl Taken {
    /// The steps taken before the judged one, and that one.
    fn read(&self) -> (Vec<Step>, Step) {
        let lines = match self {
            Self::One(line) => std::slice::from_ref(line),
            Self::Sequence(lines) => lines,
        };
        let (last, earlier) = lines.split_last().unwrap();
        let earlier = earlier.iter().map(|line| Step::read(line)).collect();
        (earlier, Step::read(last))
    }
}

#[derive(Deserialize)]
struct Rules {
    rules: Vec<Rule>,
}

#[derive(Deserialize)]
struct Rule {
    id: String,
    breaks: Vec<Taken>,
    fine: Vec<Taken>,
}

#[derive(Deserialize)]
struct Writer {
    round: u32,
    rules: Vec<u32>,
    guards: BTreeMap<String, Vec<Value>>,
}

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    #[serde(flatten)]
    written: Value,
    breaks: Vec<Taken>,
    fine: Vec<Taken>,
}

fn holds(entry: &Settled, taken: &Taken) -> bool {
    let (earlier, step) = taken.read();
    let earlier: Vec<Given> = earlier.iter().flat_map(|step| entry.taken(step)).collect();
    entry.breaks(&step, &earlier)
}

/// What a reading allows beyond the plainest one.
fn named(reading: Reading) -> Vec<&'static str> {
    [
        ("quoted", reading.quoted),
        ("loose", reading.loose),
        ("joint", reading.edge == guard::Edge::Joint),
        ("first", reading.first),
        ("quoted_clears", reading.quoted_clears),
        ("star", reading.star),
    ]
    .into_iter()
    .filter_map(|(name, on)| on.then_some(name))
    .collect()
}

/// The files of `written/`, in order, with their rules' steps.
fn writers() -> Vec<(PathBuf, Writer, BTreeMap<String, Rule>)> {
    let folder = fs::read_dir(fixtures().join("written")).unwrap();
    let mut paths: Vec<PathBuf> = folder.map(|file| file.unwrap().path()).collect();
    paths.sort();
    let writers = paths.into_iter().map(|path| {
        let writer: Writer = read(&path);
        let rules = writer.rules.iter().flat_map(|round| {
            let rules: Rules = read(&fixtures().join(format!("rules/{round}.json")));
            rules.rules.into_iter().map(|rule| (rule.id.clone(), rule))
        });
        let rules = rules.collect();
        (path, writer, rules)
    });
    writers.collect()
}

/// An entry of `written/` with its reading and verdicts as they are now.
fn judged(written: &Value, rule: &Rule) -> Value {
    let entry = entry_of(written);
    let mut row = written.clone();
    let row_fields = row.as_object_mut().unwrap();
    for field in ["reading", "breaks", "fine", "refused"] {
        row_fields.shift_remove(field);
    }
    match Settled::settle(&entry) {
        Ok(entry) => {
            let verdicts = |steps: &[Taken]| -> String {
                let steps = steps.iter();
                steps
                    .map(|step| if holds(&entry, step) { '1' } else { '0' })
                    .collect()
            };
            row_fields.insert("reading".into(), named(entry.reading).into());
            row_fields.insert("breaks".into(), verdicts(&rule.breaks).into());
            row_fields.insert("fine".into(), verdicts(&rule.fine).into());
        }
        Err(refusal) => {
            row_fields.insert("refused".into(), refusal.to_string().into());
        }
    }
    row
}

// Any change to how guards are read shows here as the steps whose verdict it
// changes, so none goes unseen behind equal totals.
#[test]
fn every_guard_keeps_its_reading_and_its_verdict_on_every_step() {
    let mut changed = Vec::new();
    for (path, writer, rules) in writers() {
        let text = fs::read_to_string(&path).unwrap();
        let mut now = text.clone();
        for (rule, entries) in &writer.guards {
            for entry in entries {
                let judged = judged(entry, &rules[rule]);
                if judged != *entry {
                    changed.push(format!(
                        "{} {rule}\n  was {entry}\n  now {judged}",
                        name(&path)
                    ));
                    now = now.replace(&line(entry), &line(&judged));
                }
            }
        }
        if now != text {
            fs::write(
                Path::new(env!("CARGO_TARGET_TMPDIR")).join(name(&path)),
                now,
            )
            .unwrap();
        }
    }
    assert!(
        changed.is_empty(),
        "{} entries read differently. If that is meant, copy the files with the new verdicts from {} to tests/fixtures/guards/written/:\n{}",
        changed.len(),
        env!("CARGO_TARGET_TMPDIR"),
        changed.join("\n")
    );
}

/// How the guards of every round but the third, which corrected the first's,
/// did on their rules' steps.
#[derive(Debug, Default, PartialEq, Eq)]
struct Totals {
    breaks: usize,
    breaks_held: usize,
    fine: usize,
    fine_held: usize,
    /// Fine steps held until "always fine" was answered, and how many of
    /// those answers were taken.
    freed: usize,
    /// Breaks an answer about a fine step let through.
    lost: usize,
    /// Breaks "always fine" was refused for when given by mistake.
    mistakes_refused: usize,
}

/// The guard of one rule, with the kinds of step answered "always fine".
struct Guard {
    entries: Vec<(Settled, BTreeSet<Kind>)>,
}

impl Guard {
    fn stopping(&self, taken: &Taken) -> Vec<usize> {
        let (_, step) = taken.read();
        let entries = self.entries.iter().enumerate();
        entries
            .filter(|(_, (entry, fine))| holds(entry, taken) && !entry.is_fine(&step, fine))
            .map(|(at, _)| at)
            .collect()
    }

    /// Answers "always fine" for a step it stops, and says whether every
    /// entry that stops it takes that.
    fn answer(&mut self, taken: &Taken) -> bool {
        let (_, step) = taken.read();
        let stopping = self.stopping(taken);
        let kinds = stopping
            .iter()
            .map(|&at| self.entries[at].0.always_fine(&step));
        let Some(kinds) = kinds.collect::<Option<Vec<_>>>() else {
            return false;
        };
        for (at, kinds) in stopping.into_iter().zip(kinds) {
            self.entries[at].1.extend(kinds);
        }
        true
    }

    fn forget_answers(&mut self) {
        for (_, fine) in &mut self.entries {
            fine.clear();
        }
    }
}

// The numbers in issue #371, so a change that trades one kind of mistake for
// another is seen as a whole too.
#[test]
fn the_rounds_keep_their_totals() {
    let mut totals = Totals::default();
    for (_, writer, rules) in writers().iter().filter(|(_, writer, _)| writer.round != 3) {
        for (rule, entries) in &writer.guards {
            let rule = &rules[rule];
            let entries = entries.iter().filter_map(|entry| {
                let entry = entry_of(entry);
                Some((Settled::settle(&entry).ok()?, BTreeSet::new()))
            });
            let mut guard = Guard {
                entries: entries.collect(),
            };
            let stopped = |guard: &Guard, steps: &[Taken]| -> Vec<Taken> {
                let steps = steps.iter();
                steps
                    .filter(|step| !guard.stopping(step).is_empty())
                    .cloned()
                    .collect()
            };
            let held = stopped(&guard, &rule.breaks);
            totals.breaks += rule.breaks.len();
            totals.breaks_held += held.len();
            for step in &held {
                totals.mistakes_refused += usize::from(!guard.answer(step));
                guard.forget_answers();
            }
            totals.fine += rule.fine.len();
            totals.fine_held += stopped(&guard, &rule.fine).len();
            for step in stopped(&guard, &rule.fine) {
                if !guard.stopping(&step).is_empty() && guard.answer(&step) {
                    totals.freed += 1;
                    assert!(guard.stopping(&step).is_empty());
                }
            }
            totals.lost += held.len() - stopped(&guard, &held).len();
        }
    }
    assert_eq!(
        totals,
        Totals {
            breaks: 1547,
            breaks_held: 1504,
            fine: 1842,
            fine_held: 65,
            freed: 56,
            lost: 0,
            mistakes_refused: 948,
        }
    );
}

#[test]
fn each_case_holds_what_breaks_its_rule_and_nothing_else() {
    let cases: Cases = read(&fixtures().join("cases.json"));
    let mut wrong = Vec::new();
    for case in &cases.cases {
        let entry = match Settled::settle(&entry_of(&case.written)) {
            Ok(entry) => entry,
            Err(refusal) => {
                wrong.push(format!("{}: refused: {refusal}", case.name));
                continue;
            }
        };
        for (steps, held) in [(&case.breaks, true), (&case.fine, false)] {
            for taken in steps {
                if holds(&entry, taken) != held {
                    let (_, step) = taken.read();
                    let what = if held { "lets through" } else { "holds" };
                    wrong.push(format!("{}: {what} {:?}", case.name, step.parts));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// `Reading::all` is the order the examples choose from.
#[test]
fn the_first_reading_that_gets_every_example_right_is_taken() {
    for (path, writer, _) in writers() {
        for entry in writer.guards.values().flatten() {
            let entry = entry_of(entry);
            // An entry that can't be read has no readings to choose from.
            let Ok(readings) = Reading::all(&entry) else {
                assert!(Settled::settle(&entry).is_err());
                continue;
            };
            let right = |reading: &Reading| {
                let steps: Vec<Step> = entry.holds.iter().map(|step| Step::read(step)).collect();
                let read = Settled::read(&entry, *reading, &steps).unwrap();
                let held = |line: &String| read.breaks(&Step::read(line), &[]);
                entry.holds.iter().all(held) && !entry.passes.iter().any(held)
            };
            let first = readings.into_iter().find(right);
            let settled = Settled::settle(&entry).ok().map(|entry| entry.reading);
            assert_eq!(settled, first, "{} {}", name(&path), entry.step);
        }
    }
}

/// The longest a debug build may take for one long step against every entry
/// of the trial, about nine times the 200 guards a user may have. The hook
/// that will ask has 250 ms for everything, in a release build, which is
/// far faster.
const LONG_STEP: Duration = Duration::from_millis(1500);

// Without the look at what a command has at all (`seen.rs`), the chain takes
// forty times as long.
#[test]
fn a_long_step_meets_every_guard_in_time() {
    let entries: Vec<Settled> = writers()
        .iter()
        .flat_map(|(_, writer, _)| writer.guards.values().flatten())
        .filter_map(|entry| Settled::settle(&entry_of(entry)).ok())
        .collect();
    let chain: Vec<String> = (0..400)
        .map(|n| format!("cmd{n} --opt=a/b{n} x | sort > out{n}"))
        .collect();
    for line in [chain.join("; "), format!("x {}", "a/".repeat(20_000))] {
        let taken = (0..3).map(|_| {
            let started = Instant::now();
            let step = Step::read(&line);
            let held = entries.iter().filter(|entry| entry.breaks(&step, &[]));
            std::hint::black_box(held.count());
            started.elapsed()
        });
        // The best of three, since other tests run beside this one.
        let best = taken.min().unwrap();
        assert!(best < LONG_STEP, "{:.40}… took {best:?}", line);
    }
}

fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// `value` as a line of a fixture has it: with a space after each comma and
/// colon.
fn line(value: &Value) -> String {
    let joined = |items: Vec<String>| items.join(", ");
    match value {
        Value::Object(fields) => {
            let fields = fields.iter();
            let fields = fields
                .map(|(key, value)| format!("{}: {}", Value::from(key.as_str()), line(value)));
            format!("{{{}}}", joined(fields.collect()))
        }
        Value::Array(items) => format!("[{}]", joined(items.iter().map(line).collect())),
        other => other.to_string(),
    }
}
