//! The question an app asks before a write makes, changes or ends a rule.
//!
//! A write runs in full inside its transaction. If it touches a rule and
//! the user has not said yes to exactly that, it is rolled back and the
//! caller gets the [`Question`] instead of a reply. So every check comes
//! before the question, nobody is asked about a write that would be
//! refused, and no lock is held while a person thinks. The question is read
//! from the rules as they were and as the write leaves them, never from the
//! call's own fields, so it shows what would be stored.

use super::{
    Memory, TITLE_LIMIT, clean,
    read::{rule_condition, standing_rule},
    schema::get,
    until::Zone,
    write::is_live,
};
use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Rules one list names, by title, before it counts the rest: an import
/// can bring hundreds, and twenty titles are a list a person reads.
pub(super) const RULES_LISTED: usize = 20;

/// Whose word lets a write touch a rule.
#[derive(Clone, Copy)]
pub enum Consent<'a> {
    /// The call's own `user_confirmed`: the command line, and an app that
    /// cannot ask.
    Flag,
    /// The user's answer in the app: the digest of the question they said
    /// yes to, or `None` before they were asked.
    App(Option<&'a str>),
    /// Nobody's: the write only finds its question, and changes nothing
    /// even where it needs none.
    Rehearsal,
}

impl Consent<'_> {
    /// Whether the app asks the user, so a rule needs no `user_confirmed`.
    pub(super) fn asks(self) -> bool {
        matches!(self, Self::App(_) | Self::Rehearsal)
    }

    /// Whether the user said yes to exactly this question.
    pub(super) fn covers(self, question: &Question) -> bool {
        match self {
            Self::Flag => true,
            Self::App(yes) => yes == Some(question.digest.as_str()),
            Self::Rehearsal => false,
        }
    }
}

/// What to ask the user, and what a yes to it covers.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Question {
    /// The words shown to the user.
    pub text: String,
    /// The words where the app shows the call's own fields beside them: what
    /// those fields do not say.
    pub brief: String,
    /// The SHA-256 of [`text`](Self::text) and of the rules it is about in
    /// full: a yes counts for nothing else, and not once one of those
    /// rules has changed.
    pub digest: String,
}

impl Question {
    /// `text`, about the rules in `seen`: those a write changes or ends as
    /// they were, and those it stores that `text` does not show in full.
    fn new<'s>(text: String, seen: impl IntoIterator<Item = &'s Seen>) -> Self {
        let rules: Vec<Value> = seen.into_iter().map(Seen::state).collect();
        let digest = crate::setup::sha256(json!([text, rules]).to_string().as_bytes());
        Self {
            brief: text.clone(),
            text,
            digest,
        }
    }
}

/// What a write came to.
#[derive(Debug)]
pub enum Outcome {
    /// It is done or refused, as the reply says.
    Reply(Value),
    /// Nothing was stored: ask the user, then make the same call again.
    Ask(Question),
}

impl From<Value> for Outcome {
    fn from(reply: Value) -> Self {
        Self::Reply(reply)
    }
}

impl Outcome {
    /// The reply of a write under [`Consent::Flag`], which asks nothing.
    pub(super) fn reply(self) -> Result<Value> {
        match self {
            Self::Reply(reply) => Ok(reply),
            Self::Ask(_) => anyhow::bail!("A write that asks nobody returned a question"),
        }
    }
}

/// A memory at one moment of a write.
pub(super) struct Seen {
    memory: Memory,
    /// Whether it is a rule sessions follow now: one that ended or was
    /// superseded is not.
    in_force: bool,
}

impl Seen {
    /// Memory `id` as `conn` has it now, or `None` when there is none.
    pub(super) fn now(conn: &Connection, id: Uuid) -> Result<Option<Self>> {
        let Some(memory) = get(conn, id)? else {
            return Ok(None);
        };
        let in_force = standing_rule(&memory) && is_live(conn, id)?;
        Ok(Some(Self { memory, in_force }))
    }

    /// The fields the question shows, which are what an agent follows.
    fn shown(&self) -> [&str; 6] {
        let m = &self.memory;
        [
            &m.title, &m.content, &m.context, &m.reason, &m.scope, &m.project,
        ]
    }

    /// Whether the user would read the same rule in both.
    fn reads_as(&self, other: &Self) -> bool {
        self.shown() == other.shown() && self.memory.until == other.memory.until
    }

    /// All that tells one version of the rule from another, for a digest.
    fn state(&self) -> Value {
        json!([
            self.memory.id,
            self.memory.memory_type,
            self.in_force,
            self.shown(),
            self.memory.until
        ])
    }
}

/// Every rule in the store by id, in force or not.
pub(super) fn rules(conn: &Connection) -> Result<BTreeMap<Uuid, Seen>> {
    let ids = conn
        .prepare(&format!(
            "SELECT id FROM memories WHERE {}",
            rule_condition()
        ))?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut rules = BTreeMap::new();
    for id in ids {
        let id = Uuid::parse_str(&id)?;
        rules.extend(Seen::now(conn, id)?.map(|seen| (id, seen)));
    }
    Ok(rules)
}

/// What a write that touches many memories does to the rules, from
/// [`rules`] before and after it.
#[derive(Default)]
struct Changes<'a> {
    /// New ones, and those in force again.
    adds: Vec<&'a Seen>,
    /// Those that read differently now, as they were and as they are.
    changes: Vec<(&'a Seen, &'a Seen)>,
    /// Those no longer in force, as they were.
    ends: Vec<&'a Seen>,
}

impl<'a> Changes<'a> {
    fn between(before: &'a BTreeMap<Uuid, Seen>, after: &'a BTreeMap<Uuid, Seen>) -> Self {
        let mut found = Self::default();
        for (id, now) in after {
            match before.get(id) {
                Some(was) if was.in_force && !now.in_force => {}
                Some(was) if was.in_force == now.in_force => {
                    if !was.reads_as(now) {
                        found.changes.push((was, now));
                    }
                }
                _ if now.in_force => found.adds.push(now),
                _ => {}
            }
        }
        found.ends = before
            .iter()
            .filter(|(id, was)| was.in_force && !after.get(id).is_some_and(|now| now.in_force))
            .map(|(_, was)| was)
            .collect();
        found
    }
}

/// The question an import needs, or the undoing of one, as `what` names
/// it: one for all the rules it adds, changes and ends, with their number,
/// or for a single rule that rule in full. `None` when it leaves every rule
/// as it was.
pub(super) fn of_import(
    what: &str,
    before: &BTreeMap<Uuid, Seen>,
    after: &BTreeMap<Uuid, Seen>,
    zone: Zone,
) -> Option<Question> {
    let found = Changes::between(before, after);
    let what = visible(what);
    let lines = match (&*found.adds, &*found.changes, &*found.ends) {
        ([], [], []) => return None,
        ([rule], [], []) => in_full(&format!("{what}, which adds a rule"), &rule.memory, zone),
        ([], [(was, now)], []) => {
            let ask = format!("{what}, which changes your rule");
            let mut lines = in_full(&ask, &now.memory, zone);
            lines.extend(earlier(&was.memory, &now.memory, zone));
            lines
        }
        ([], [], [rule]) => in_full(&format!("{what}, which ends your rule"), &rule.memory, zone),
        _ => many(&what, &found),
    };
    // The titles are not the rules: the yes covers their full text, so a
    // file changed while the question is open asks again.
    let seen = found
        .adds
        .iter()
        .chain(&found.ends)
        .copied()
        .chain(found.changes.iter().flat_map(|(was, now)| [*was, *now]));
    Some(Question::new(lines.join("\n"), seen))
}

/// The question a forget of `count` memories needs, from [`rules`] before
/// and after it. `None` when no rule in force goes.
pub(super) fn of_forget(
    before: &BTreeMap<Uuid, Seen>,
    after: &BTreeMap<Uuid, Seen>,
    count: usize,
    zone: Zone,
) -> Option<Question> {
    let gone = Changes::between(before, after).ends;
    let mut lines = match gone.as_slice() {
        [] => return None,
        [one] => in_full("Forget your rule", &one.memory, zone),
        several => {
            let mut lines = vec![format!("Forget {} of your rules?", several.len())];
            lines.extend(listed(several.iter().map(|seen| named(&seen.memory))));
            lines.push(TITLES_ONLY.into());
            lines
        }
    };
    match count.saturating_sub(gone.len()) {
        0 => {}
        1 => lines.push("1 other memory goes too.".into()),
        others => lines.push(format!("{others} other memories go too.")),
    }
    Some(Question::new(lines.join("\n"), gone))
}

/// The question before `rule`'s condition ends it, on what the agent saw.
/// `None` for a note, or a rule already out of force.
pub(super) fn of_end(rule: &Seen, evidence: &str, zone: Zone) -> Option<Question> {
    if !rule.in_force {
        return None;
    }
    let mut lines = in_full("End your rule", &rule.memory, zone);
    lines.push(format!("What the agent saw: {}", visible(evidence)));
    Some(Question::new(lines.join("\n"), [rule]))
}

/// The question a write needs, read inside its transaction once it has
/// written: `before` holds the memories it changes or supersedes as they
/// were, and `written` is the memory it stored. `None` when it leaves every
/// rule as it was.
pub(super) fn of(
    conn: &Connection,
    before: &[Seen],
    written: Uuid,
    zone: Zone,
) -> Result<Option<Question>> {
    let Some(after) = Seen::now(conn, written)? else {
        return Ok(None);
    };
    let was = before.iter().find(|seen| seen.memory.id == written);
    let mut ended = Vec::new();
    for seen in before.iter().filter(|seen| seen.in_force) {
        if !Seen::now(conn, seen.memory.id)?.is_some_and(|now| now.in_force) {
            ended.push(seen);
        }
    }
    // A rule out of force is still one: its new words would come back with
    // it when it is reopened.
    let unchanged = was.is_some_and(|was| {
        standing_rule(&was.memory) && was.reads_as(&after) && was.in_force == after.in_force
    });
    let asks = standing_rule(&after.memory) && !unchanged;
    if !asks && ended.is_empty() {
        return Ok(None);
    }
    let text = wording(&after, was, &ended, zone);
    let touched = before.iter().filter(|seen| standing_rule(&seen.memory));
    let mut question = Question::new(text, touched);
    if let Some(brief) = brief(&after, was, &ended, zone) {
        question.brief = brief;
    }
    Ok(Some(question))
}

// The question's words. The first line is the whole question; the lines
// after it give the rule in full, or name the rules when there are many.

/// `ask` about `rule`, then all it says.
fn in_full(ask: &str, rule: &Memory, zone: Zone) -> Vec<String> {
    let mut lines = vec![format!("{ask} for {}: {}?", place(rule), title(rule))];
    if rule.content != rule.title {
        lines.push(visible(&rule.content));
    }
    lines.extend(notes(rule, zone));
    lines
}

/// Said below a list of rules: a title can be harmless where its text is
/// not.
const TITLES_ONLY: &str = "These are only their titles, not their full text.";

/// What an import or its undo, `what`, does to several rules, by title.
fn many(what: &str, found: &Changes<'_>) -> Vec<String> {
    let adds = found.adds.iter().map(|seen| named(&seen.memory));
    let ends = found.ends.iter().map(|seen| named(&seen.memory));
    // One that moved, or has another title, says what it was: a rule for
    // one project may now hold in every one.
    let changes = found.changes.iter().map(|(was, now)| {
        let (was, now) = (named(&was.memory), named(&now.memory));
        if was == now {
            now
        } else {
            format!("{now}, before: {was}")
        }
    });
    let parts: Vec<(&str, usize, Vec<String>)> = [
        ("adds", found.adds.len(), listed(adds)),
        ("changes", found.changes.len(), listed(changes)),
        ("ends", found.ends.len(), listed(ends)),
    ]
    .into_iter()
    .filter(|(_, count, _)| *count > 0)
    .collect();
    let counts: Vec<String> = parts
        .iter()
        .map(|(verb, count, _)| {
            let unit = if *count == 1 { "rule" } else { "rules" };
            format!("{verb} {count} {unit}")
        })
        .collect();
    let counts = match counts.as_slice() {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        only => only.concat(),
    };
    let mut lines = vec![format!("{what}, which {counts}?")];
    for (verb, _, rules) in parts {
        lines.push(format!("It {verb}:"));
        lines.extend(rules);
    }
    lines.push(TITLES_ONLY.into());
    lines
}

/// A rule's title and where it holds.
fn named(rule: &Memory) -> String {
    format!("{} ({})", title(rule), place(rule))
}

/// `rules` as a list, up to [`RULES_LISTED`] and then the number left.
fn listed(rules: impl ExactSizeIterator<Item = String>) -> Vec<String> {
    let left = rules.len().saturating_sub(RULES_LISTED);
    let mut lines: Vec<String> = rules
        .take(RULES_LISTED)
        .map(|rule| format!("- {rule}"))
        .collect();
    if left > 0 {
        lines.push(format!("- and {left} more"));
    }
    lines
}

/// The words for one memory stored: a new or changed rule and what it
/// replaces, or the rules a note ends.
fn wording(after: &Seen, was: Option<&Seen>, ended: &[&Seen], zone: Zone) -> String {
    let rule = &after.memory;
    if !standing_rule(rule) {
        let [first, others @ ..] = ended else {
            return String::new();
        };
        let mut lines = match others {
            [] => in_full("End your rule", &first.memory, zone),
            _ => {
                let mut lines = vec![format!(
                    "End {} of your rules for {}?",
                    ended.len(),
                    place(&first.memory)
                )];
                lines.extend(
                    ended
                        .iter()
                        .map(|seen| format!("- {}", title(&seen.memory))),
                );
                lines
            }
        };
        let kind = visible(&rule.memory_type);
        lines.push(if was.is_some() {
            format!("It would stay as a note ({kind}): {}", title(rule))
        } else {
            format!("A note ({kind}) would take its place: {}", title(rule))
        });
        return lines.join("\n");
    }
    let was = was.filter(|was| standing_rule(&was.memory));
    let ask = match was {
        Some(_) => "Change your rule",
        None => "Save as your rule",
    };
    let mut lines = in_full(ask, rule, zone);
    if let Some(was) = was {
        lines.extend(earlier(&was.memory, rule, zone));
    }
    lines.extend(replaced(ended));
    lines.join("\n")
}

/// The rules in `ended`, which a rule stored in their place replaces.
fn replaced(ended: &[&Seen]) -> Vec<String> {
    match ended {
        [] => vec![],
        [one] => vec![format!("Replaces your rule: {}", title(&one.memory))],
        several => {
            let mut lines = vec![format!("Replaces {} of your rules:", several.len())];
            lines.extend(
                several
                    .iter()
                    .map(|seen| format!("- {}", title(&seen.memory))),
            );
            lines
        }
    }
}

/// The words for a rule stored where the app shows the call: it becomes a
/// rule, where, and what it replaces; for a changed one, which rule and what
/// it said before. `None` when the call's fields do not show the rule as it
/// would read: it was a note, or hides characters [`visible`] writes out.
fn brief(after: &Seen, was: Option<&Seen>, ended: &[&Seen], zone: Zone) -> Option<String> {
    let rule = &after.memory;
    let shown = after.shown().iter().all(|text| visible(text) == **text);
    if !standing_rule(rule) || !shown {
        return None;
    }
    let mut lines = match was {
        None => vec![format!("Save as your rule for {}?", place(rule))],
        Some(was) if standing_rule(&was.memory) => {
            let was = &was.memory;
            let mut lines = vec![format!(
                "Change your rule for {}: {}?",
                place(rule),
                title(was)
            )];
            // The first line names it by its old title.
            let titled = format!("Title before: {}", title(was));
            lines.extend(
                earlier(was, rule, zone)
                    .into_iter()
                    .filter(|line| *line != titled),
            );
            lines
        }
        Some(_) => return None,
    };
    lines.extend(replaced(ended));
    Some(lines.join("\n"))
}

/// A rule's situation, reason and end, one line for each it has.
fn notes(rule: &Memory, zone: Zone) -> Vec<String> {
    let until = rule.until.as_ref().map(|until| until.echo(zone));
    [
        ("Applies when", rule.context.as_str()),
        ("Reason", rule.reason.as_str()),
        ("Holds", until.as_deref().unwrap_or_default()),
    ]
    .into_iter()
    .filter(|(_, text)| !text.is_empty())
    .map(|(name, text)| format!("{name}: {}", visible(text)))
    .collect()
}

/// What a changed rule said before, one line for each part that differs.
fn earlier(was: &Memory, now: &Memory, zone: Zone) -> Vec<String> {
    let mut lines = Vec::new();
    if (&was.scope, &was.project) != (&now.scope, &now.project) {
        lines.push(format!("Before, it was for: {}", place(was)));
    }
    if was.title != now.title {
        lines.push(format!("Title before: {}", title(was)));
    }
    if was.content != now.content {
        lines.push(format!("Text before: {}", visible(&was.content)));
    }
    let kept = notes(now, zone);
    lines.extend(
        notes(was, zone)
            .into_iter()
            .filter(|line| !kept.contains(line))
            .map(|line| format!("Before: {line}")),
    );
    lines
}

/// Where a rule holds, in words.
fn place(rule: &Memory) -> String {
    if rule.scope == "global" {
        "every project".into()
    } else {
        visible(&rule.project)
    }
}

/// A memory's title, or the start of its text for one stored without.
fn title(memory: &Memory) -> String {
    if memory.title.is_empty() {
        visible(&clean(&memory.content, TITLE_LIMIT))
    } else {
        visible(&memory.title)
    }
}

/// `text` with every character that could hide or reorder words written
/// out, such as `<U+202E>`: the user must see all of what they agree to.
/// Joiners and direction marks that Arabic, Hebrew, Persian or emoji text
/// needs stay as they are.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hides = c.is_control()
            || matches!(c,
                // Soft hyphen, zero-width space, word joiner and the
                // invisible operators, byte-order mark.
                '\u{AD}' | '\u{200B}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}'
                // Embeddings, overrides and isolates of text direction.
                | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                // Tags and further variation selectors, which can carry
                // whole sentences no one sees.
                | '\u{E0000}'..='\u{E0FFF}');
        if hides {
            out.push_str(&format!("<U+{:04X}>", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{
        schema::connect,
        transfer::{export_named, import_named_with},
        write::{forget_with, record_with, update_with},
    };
    use std::path::{Path, PathBuf};

    const TABS: &str = "Always use tabs";

    struct Store {
        _dir: tempfile::TempDir,
        db: PathBuf,
    }

    fn store() -> Store {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("m.sqlite3");
        Store { _dir: dir, db }
    }

    /// `given` over a global rule titled `title`, without `user_confirmed`:
    /// where the app asks, an agent need not vouch for a rule.
    fn rule(title: &str, given: Value) -> Value {
        let mut value = json!({"type":"preference","category":"style","title":title,
            "content":format!("{title}, in every file."),"scope":"global"});
        value
            .as_object_mut()
            .unwrap()
            .extend(given.as_object().unwrap().clone());
        value
    }

    fn record(db: &Path, input: &Value, consent: Consent<'_>) -> Outcome {
        let input = serde_json::from_value(input.clone()).unwrap();
        record_with(db, input, Zone::Hosted, consent).unwrap()
    }

    fn update(db: &Path, input: &Value, consent: Consent<'_>) -> Outcome {
        let input = serde_json::from_value(input.clone()).unwrap();
        update_with(db, input, Zone::Hosted, consent).unwrap()
    }

    fn forget(db: &Path, input: &Value, consent: Consent<'_>) -> Outcome {
        let input = serde_json::from_value(input.clone()).unwrap();
        forget_with(db, input, Zone::Hosted, consent).unwrap()
    }

    fn import(db: &Path, input: &Value, consent: Consent<'_>) -> Outcome {
        import_named_with(
            db,
            &serde_json::from_value(input.clone()).unwrap(),
            Zone::Hosted,
            consent,
        )
        .unwrap()
    }

    fn asked(outcome: Outcome) -> Question {
        match outcome {
            Outcome::Ask(question) => question,
            Outcome::Reply(reply) => panic!("nobody was asked: {reply}"),
        }
    }

    fn reply(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Reply(reply) => reply,
            Outcome::Ask(question) => panic!("asked: {}", question.text),
        }
    }

    /// Stores `input` as an app that cannot ask does, and returns its id.
    fn stored(db: &Path, input: &Value) -> Uuid {
        let mut input = input.clone();
        input["user_confirmed"] = json!(true);
        let out = reply(record(db, &input, Consent::Flag));
        assert_eq!(out["stored"], true, "{out}");
        serde_json::from_value(out["id"].clone()).unwrap()
    }

    /// Everything the store holds, history included.
    fn contents(db: &Path) -> (Vec<Memory>, i64) {
        let conn = connect(db).unwrap();
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM memories ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let events = conn
            .query_row("SELECT count(*) FROM memory_events", [], |r| r.get(0))
            .unwrap();
        let memories = ids
            .iter()
            .map(|id| get(&conn, Uuid::parse_str(id).unwrap()).unwrap().unwrap())
            .collect();
        (memories, events)
    }

    /// Asks for `input` and checks that nothing was stored meanwhile.
    fn held(
        db: &Path,
        input: &Value,
        send: fn(&Path, &Value, Consent<'_>) -> Outcome,
        yes: Option<&str>,
    ) -> Question {
        let was = serde_json::to_value(contents(db)).unwrap();
        let question = asked(send(db, input, Consent::App(yes)));
        assert_eq!(serde_json::to_value(contents(db)).unwrap(), was);
        question
    }

    #[test]
    fn a_new_rule_is_stored_only_with_a_yes_to_its_own_question() {
        let s = store();
        let tabs = rule(TABS, json!({}));
        let question = held(&s.db, &tabs, record, None);
        assert_eq!(
            question.text,
            "Save as your rule for every project: Always use tabs?\nAlways use tabs, in every file."
        );
        // The agent's word that the user agreed is not the user's answer.
        let vouched = rule(TABS, json!({"user_confirmed":true}));
        assert_eq!(held(&s.db, &vouched, record, None), question);
        // A yes to one rule is none to another, nor to the same words for
        // another place.
        let spaces = rule("Always use spaces", json!({}));
        let here = rule(
            TABS,
            json!({"scope":"project","project":"github.com/acme/app"}),
        );
        for other in [&spaces, &here] {
            let again = held(&s.db, other, record, Some(&question.digest));
            assert_ne!(again.digest, question.digest);
        }
        let out = reply(record(&s.db, &tabs, Consent::App(Some(&question.digest))));
        assert_eq!(
            (&out["stored"], &out["status"]),
            (&json!(true), &json!("confirmed"))
        );
    }

    #[test]
    fn a_write_that_leaves_every_rule_as_it_was_asks_nobody() {
        let s = store();
        let origin = json!({"origin":"claude:session/a"});
        let tabs = stored(&s.db, &rule(TABS, origin.clone()));
        let app = Consent::App(None);
        for (input, why) in [
            (
                json!({"type":"lesson","category":"style","title":"T","content":"Tabs broke the YAML.",
                "scope":"project","project":"acme","source":"observed","evidence":"seen"}),
                "a note",
            ),
            (
                json!({"type":"preference","category":"mood","title":"P","content":"Likes short replies.",
                "scope":"project","project":"acme","source":"observed","evidence":"seen"}),
                "an observation",
            ),
            (
                json!({"type":"fact","category":"home","title":"F","content":"The office is in Oslo.",
                "scope":"global","user_confirmed":true}),
                "the user's fact",
            ),
            (
                rule(TABS, json!({"confirms":tabs,"user_confirmed":true})),
                "said again",
            ),
            (rule(TABS, origin), "a rule already stored"),
        ] {
            assert_eq!(reply(record(&s.db, &input, app))["stored"], true, "{why}");
        }
        for (change, why) in [
            (json!({}), "a confirmation"),
            (json!({"category":"layout"}), "its category"),
            (json!({"evidence":"typed it"}), "its evidence"),
            (
                json!({"applies_to":[{"command":"git commit"}]}),
                "its targets",
            ),
            (json!({"guard":[]}), "its guard"),
        ] {
            let mut input = json!({"memory_id":tabs,"user_confirmed":true});
            input
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert_eq!(reply(update(&s.db, &input, app))["updated"], true, "{why}");
        }
    }

    #[test]
    fn without_the_flag_only_a_question_about_a_rule_stands_in_for_it() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({})));
        let fact = rule(
            "Oslo",
            json!({"type":"fact","content":"The office is in Oslo."}),
        );
        let app = Consent::App(None);
        for input in [&fact, &rule(TABS, json!({"confirms":tabs}))] {
            let reason = reply(record(&s.db, input, app))["reason"].to_string();
            assert!(reason.contains("pass user_confirmed"), "{reason}");
        }
        let fact = stored(&s.db, &fact);
        let was = serde_json::to_value(contents(&s.db)).unwrap();
        for input in [
            json!({"memory_id":fact,"content":"The office is in Bergen."}),
            json!({"memory_id":fact,"title":"Bergen"}),
            json!({"memory_id":tabs,"category":"layout"}),
            json!({"memory_id":tabs,"distinct_from":[fact]}),
        ] {
            let reason = reply(update(&s.db, &input, app))["reason"].to_string();
            assert!(reason.contains("pass user_confirmed"), "{input}: {reason}");
        }
        assert_eq!(serde_json::to_value(contents(&s.db)).unwrap(), was);
    }

    #[test]
    fn nobody_is_asked_about_a_write_that_would_be_refused() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({})));
        let app = Consent::App(None);
        let long = rule(&"t".repeat(TITLE_LIMIT + 1), json!({}));
        let gone = rule("Spaces", json!({"supersedes":[Uuid::new_v4()]}));
        let similar = rule("Always use tabs here", json!({}));
        for (input, why) in [
            (&long, "title has 121 characters"),
            (&gone, "Superseded memory does not exist"),
            (&similar, "similar memories exist"),
        ] {
            let reason = reply(record(&s.db, input, app))["reason"].to_string();
            assert!(reason.contains(why), "{reason}");
        }
        // The answer to a similar memory is no part of the question, so a
        // yes given before it still counts.
        let distinct = rule("Always use tabs here", json!({"distinct_from":[tabs]}));
        let question = held(&s.db, &distinct, record, None);
        let out = reply(record(
            &s.db,
            &distinct,
            Consent::App(Some(&question.digest)),
        ));
        assert_eq!(out["stored"], true);
    }

    #[test]
    fn an_update_asks_about_each_part_of_a_rule_and_shows_what_it_was() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({"context":"In code."})));
        let head = "Change your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nApplies when: In code.";
        for (change, text) in [
            (json!({"title":"Tabs"}), "Change your rule for every project: Tabs?\nAlways use tabs, in every file.\nApplies when: In code.\nTitle before: Always use tabs".to_owned()),
            (json!({"content":"Tabs only."}), "Change your rule for every project: Always use tabs?\nTabs only.\nApplies when: In code.\nText before: Always use tabs, in every file.".to_owned()),
            (json!({"context":"In Go."}), "Change your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nApplies when: In Go.\nBefore: Applies when: In code.".to_owned()),
            (json!({"reason":"Diffs."}), format!("{head}\nReason: Diffs.")),
            (json!({"until":{"date":"2999-01-01T00:00:00Z"}}), format!("{head}\nHolds: until 2999-01-01T00:00:00Z")),
            (json!({"scope":"project","project":"acme"}), "Change your rule for acme: Always use tabs?\nAlways use tabs, in every file.\nApplies when: In code.\nBefore, it was for: every project".to_owned()),
            (json!({"type":"fact"}), "End your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nApplies when: In code.\nIt would stay as a note (fact): Always use tabs".to_owned()),
        ] {
            let mut input = json!({"memory_id":tabs});
            input.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            assert_eq!(held(&s.db, &input, update, None).text, text);
        }
        let input = json!({"memory_id":tabs,"content":"Tabs only."});
        let yes = held(&s.db, &input, update, None).digest;
        assert_eq!(
            reply(update(&s.db, &input, Consent::App(Some(&yes))))["updated"],
            true
        );
    }

    #[test]
    fn a_note_that_becomes_a_rule_asks_as_a_new_one() {
        let s = store();
        let note = stored(
            &s.db,
            &rule(TABS, json!({"source":"observed","evidence":"seen"})),
        );
        let question = held(&s.db, &json!({"memory_id":note}), update, None);
        assert!(
            question
                .text
                .starts_with("Save as your rule for every project: Always use tabs?"),
            "{}",
            question.text
        );
    }

    #[test]
    fn a_rule_that_ended_asks_before_it_is_in_force_again() {
        let s = store();
        let until = json!({"text":"the linter is in"});
        let tabs = stored(&s.db, &rule(TABS, json!({"until":until})));
        connect(&s.db)
            .unwrap()
            .execute(
                "INSERT INTO memory_ended(memory_id,how,evidence,origin) VALUES (?1,'evidence','seen','')",
                [tabs.to_string()],
            )
            .unwrap();
        let input = json!({"memory_id":tabs,"until":until});
        held(&s.db, &input, update, None);
        // New words for it would come back with it, so they ask as well.
        held(
            &s.db,
            &json!({"memory_id":tabs,"title":"Tabs"}),
            update,
            None,
        );
    }

    #[test]
    fn a_question_names_every_rule_the_write_ends() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({})));
        let spaces = stored(&s.db, &rule("Indent YAML by two", json!({})));
        let new = |more: Value| rule("Let the formatter indent", more);
        let one = held(&s.db, &new(json!({"supersedes":[tabs]})), record, None);
        assert!(
            one.text.ends_with("\nReplaces your rule: Always use tabs"),
            "{}",
            one.text
        );
        let both = held(
            &s.db,
            &new(json!({"supersedes":[tabs, spaces]})),
            record,
            None,
        );
        assert!(
            both.text.contains("\nReplaces 2 of your rules:\n- "),
            "{}",
            both.text
        );
        for title in [TABS, "Indent YAML by two"] {
            assert!(both.text.contains(&format!("\n- {title}")), "{}", both.text);
        }
        // A note makes no rule, and still ends one.
        let fact = json!({"type":"fact","supersedes":[tabs],"user_confirmed":true});
        assert_eq!(
            held(&s.db, &new(fact), record, None).text,
            "End your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nA note (fact) would take its place: Let the formatter indent"
        );
        let fact = json!({"type":"fact","supersedes":[tabs, spaces],"user_confirmed":true});
        let text = held(&s.db, &new(fact), record, None).text;
        assert!(
            text.starts_with("End 2 of your rules for every project?\n- "),
            "{text}"
        );
    }

    #[test]
    fn a_yes_ends_with_the_rule_it_was_given_about() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({})));
        let input = rule("Let the formatter indent", json!({"supersedes":[tabs]}));
        let question = held(&s.db, &input, record, None);
        // The replaced rule gains a reason while the question is open. The
        // question names it by its title, so its words stay the same.
        let change = json!({"memory_id":tabs,"reason":"Screen readers.","user_confirmed":true});
        assert_eq!(
            reply(update(&s.db, &change, Consent::Flag))["updated"],
            true
        );
        let again = held(&s.db, &input, record, Some(&question.digest));
        assert_eq!(again.text, question.text);
        assert_ne!(again.digest, question.digest);
    }

    /// The copies of the store a forget made before it deleted.
    fn copies(db: &Path) -> usize {
        std::fs::read_dir(db.with_file_name("backups")).map_or(0, |files| {
            files
                .filter(|file| {
                    let name = file.as_ref().unwrap().file_name();
                    name.to_string_lossy().contains("-forget-")
                })
                .count()
        })
    }

    #[test]
    fn forgetting_a_rule_in_force_asks_and_a_note_needs_the_flag() {
        let s = store();
        let tabs = stored(&s.db, &rule(TABS, json!({"context":"In code."})));
        let question = held(&s.db, &json!({"memory_id":tabs}), forget, None);
        assert_eq!(
            question.text,
            "Forget your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nApplies when: In code."
        );
        let fact = stored(&s.db, &rule("Oslo", json!({"type":"fact"})));
        let mut input = json!({"memory_id":fact});
        let reason = reply(forget(&s.db, &input, Consent::App(None)))["reason"].to_string();
        assert!(reason.contains("pass user_confirmed"), "{reason}");
        input["user_confirmed"] = json!(true);
        assert_eq!(
            reply(forget(&s.db, &input, Consent::App(None)))["deleted"],
            true
        );
        let yes = Consent::App(Some(&question.digest));
        assert_eq!(
            reply(forget(&s.db, &json!({"memory_id":tabs}), yes))["deleted"],
            true
        );
    }

    #[test]
    fn forgetting_a_conversation_asks_once_and_copies_the_store_only_after_a_yes() {
        let s = store();
        let chat = "claude:session/a";
        let from = |title: &str, more: Value| {
            let mut input = rule(title, more);
            input["origin"] = json!(chat);
            stored(&s.db, &input)
        };
        from(TABS, json!({}));
        from(
            "Indent YAML by two",
            json!({"scope":"project","project":"acme"}),
        );
        from(
            "Oslo",
            json!({"type":"fact","content":"The office is in Oslo."}),
        );
        // A rule that ended is no longer followed, and still goes.
        let lint = from("Lint by hand", json!({"until":{"text":"the linter is in"}}));
        let end = json!({"memory_id":lint,"ended":"`just lint` passed.","user_confirmed":true});
        reply(update(&s.db, &end, Consent::Flag));
        // Stated elsewhere too, so it stays and no question names it.
        from("Sign commits", json!({}));
        let kept = &contents(&s.db).0;
        let kept = kept.iter().find(|m| m.title == "Sign commits").unwrap().id;
        let again = rule(
            "Sign commits",
            json!({"confirms":kept,"origin":"claude:session/b","user_confirmed":true}),
        );
        reply(record(&s.db, &again, Consent::Flag));

        let input = json!({"origin":chat});
        let question = held(&s.db, &input, forget, None);
        let mut lines: Vec<&str> = question.text.lines().collect();
        lines[1..3].sort_unstable();
        assert_eq!(
            lines,
            [
                "Forget 2 of your rules?",
                "- Always use tabs (every project)",
                "- Indent YAML by two (acme)",
                TITLES_ONLY,
                "2 other memories go too."
            ]
        );
        assert_eq!(copies(&s.db), 0, "a question left a copy behind");
        let out = reply(forget(&s.db, &input, Consent::App(Some(&question.digest))));
        assert_eq!((&out["count"], copies(&s.db)), (&json!(4), 1), "{out}");
    }

    #[test]
    fn a_rule_s_condition_ends_it_only_on_a_yes_to_the_evidence_shown() {
        let s = store();
        let until = json!({"until":{"text":"the linter is in"}});
        let tabs = stored(&s.db, &rule(TABS, until.clone()));
        let input = json!({"memory_id":tabs,"ended":"`just lint` passed."});
        let question = held(&s.db, &input, update, None);
        assert_eq!(
            question.text,
            "End your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nHolds: until an agent reports, with evidence, that the linter is in\nWhat the agent saw: `just lint` passed."
        );
        let other = json!({"memory_id":tabs,"ended":"I think so."});
        held(&s.db, &other, update, Some(&question.digest));
        let yes = Consent::App(Some(&question.digest));
        assert_eq!(reply(update(&s.db, &input, yes))["ended"], true);
        // Out of force it is no longer followed, so forgetting it takes the
        // flag, as a note does.
        let gone = json!({"memory_id":tabs,"user_confirmed":true});
        assert_eq!(
            reply(forget(&s.db, &gone, Consent::App(None)))["deleted"],
            true
        );
        // An agent's note ends on the evidence alone.
        let mut note = rule("Lint by hand", until);
        note["type"] = json!("lesson");
        let note = stored(&s.db, &note);
        let input = json!({"memory_id":note,"ended":"`just lint` passed."});
        assert_eq!(
            reply(update(&s.db, &input, Consent::App(None)))["ended"],
            true
        );
    }

    /// Exports what `from` holds as `shared.json` into `to`'s exports.
    fn shared(from: &Path, to: &Path) {
        let request = json!({"name":"shared.json","overwrite":true});
        for db in [from, to] {
            export_named(db, &serde_json::from_value(request.clone()).unwrap()).unwrap();
        }
        let file = |db: &Path| db.with_file_name("exports").join("shared.json");
        std::fs::write(file(to), std::fs::read(file(from)).unwrap()).unwrap();
    }

    #[test]
    fn an_import_asks_once_with_the_number_of_rules_and_so_does_its_undo() {
        let (from, to) = (store(), store());
        let tabs = stored(&from.db, &rule(TABS, json!({})));
        let spaces = stored(&from.db, &rule("Indent YAML by two", json!({})));
        shared(&from.db, &to.db);
        let input = json!({"name":"shared.json","apply":true,"on_conflict":"use-file"});
        let first = held(&to.db, &input, import, None);
        assert!(
            first
                .text
                .starts_with("Import shared.json, which adds 2 rules?\nIt adds:\n- "),
            "{}",
            first.text
        );
        for line in [
            "- Always use tabs (every project)",
            "- Indent YAML by two (every project)",
        ] {
            assert!(
                first.text.lines().any(|shown| shown == line),
                "{}",
                first.text
            );
        }
        // The file changes while the question is open: the titles shown are
        // the same, the rule is not.
        let edit = |change: Value| {
            let mut input = change;
            input["user_confirmed"] = json!(true);
            assert_eq!(
                reply(update(&from.db, &input, Consent::Flag))["updated"],
                true
            );
            shared(&from.db, &to.db);
        };
        edit(json!({"memory_id":tabs,"content":"Tabs, but not in YAML."}));
        let second = held(&to.db, &input, import, Some(&first.digest));
        assert_eq!(second.text, first.text);
        let out = reply(import(&to.db, &input, Consent::App(Some(&second.digest))));
        assert_eq!(out["applied"], true, "{out}");
        assert!(out.get("reason").is_none(), "{out}");

        // Taking the file's side of a conflict changes one and ends one. The
        // changed one also moves, which its new title and place hide.
        edit(json!({"memory_id":tabs,"scope":"project","project":"acme"}));
        edit(json!({"memory_id":spaces,"type":"fact"}));
        let third = held(&to.db, &input, import, None);
        assert_eq!(
            third.text,
            format!(
                "Import shared.json, which changes 1 rule and ends 1 rule?\nIt changes:\n- Always use tabs (acme), before: Always use tabs (every project)\nIt ends:\n- Indent YAML by two (every project)\n{TITLES_ONLY}"
            )
        );
        let undo = json!({"import":out["import"]});
        let question = held(&to.db, &undo, forget, None);
        let name = out["import"].as_str().unwrap();
        assert!(
            question
                .text
                .starts_with(&format!("Undo the import {name}, which ends 2 rules?")),
            "{}",
            question.text
        );
        assert_eq!(copies(&to.db), 0);
    }

    #[test]
    fn an_import_of_a_single_rule_shows_it_in_full() {
        let (from, to) = (store(), store());
        let tabs = stored(&from.db, &rule(TABS, json!({})));
        let input = json!({"name":"shared.json","apply":true,"on_conflict":"use-file"});
        let next = || {
            shared(&from.db, &to.db);
            let question = held(&to.db, &input, import, None);
            let yes = Consent::App(Some(&question.digest));
            assert_eq!(reply(import(&to.db, &input, yes))["applied"], true);
            question.text
        };
        let edit = |change: Value| {
            let mut input = json!({"memory_id":tabs,"user_confirmed":true});
            input
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert_eq!(
                reply(update(&from.db, &input, Consent::Flag))["updated"],
                true
            );
        };
        assert_eq!(
            next(),
            "Import shared.json, which adds a rule for every project: Always use tabs?\nAlways use tabs, in every file."
        );
        edit(json!({"scope":"project","project":"acme","content":"Tabs."}));
        assert_eq!(
            next(),
            "Import shared.json, which changes your rule for acme: Always use tabs?\nTabs.\nBefore, it was for: every project\nText before: Always use tabs, in every file."
        );
        edit(json!({"type":"fact"}));
        assert_eq!(
            next(),
            "Import shared.json, which ends your rule for acme: Always use tabs?\nTabs."
        );
    }

    #[test]
    fn a_forget_that_would_do_nothing_says_why_without_the_flag() {
        let (from, to) = (store(), store());
        stored(
            &from.db,
            &rule("Oslo", json!({"type":"fact","origin":"claude:session/a"})),
        );
        shared(&from.db, &to.db);
        let input = json!({"name":"shared.json","apply":true,"user_confirmed":true});
        let name = reply(import(&to.db, &input, Consent::Flag))["import"].clone();
        let undo = json!({"import":name});
        let reason = |input: &Value| {
            let reply = reply(forget(&to.db, input, Consent::App(None)));
            assert_eq!(reply["deleted"], false, "{reply}");
            reply["reason"].to_string()
        };
        assert!(reason(&undo).contains("pass user_confirmed"));
        let mut yes = undo.clone();
        yes["user_confirmed"] = json!(true);
        assert_eq!(reply(forget(&to.db, &yes, Consent::Flag))["deleted"], true);
        for (input, why) in [
            (json!({"memory_id":Uuid::new_v4()}), "No memory has this id"),
            (json!({"memory_id":"0000abcd"}), "0000abcd"),
            (json!({}), "Give exactly one of"),
            (undo, "This import was undone already"),
        ] {
            let reason = reason(&input);
            assert!(
                reason.contains(why) && !reason.contains("user_confirmed"),
                "{reason}"
            );
        }
        // A memory another conversation stated too stays, and still loses
        // this one's name: that takes the flag.
        let kept = stored(
            &to.db,
            &rule("Bergen", json!({"type":"fact","origin":"claude:session/a"})),
        );
        let again = json!({"type":"fact","confirms":kept,"origin":"claude:session/b","user_confirmed":true});
        reply(record(&to.db, &rule("Bergen", again), Consent::Flag));
        assert!(reason(&json!({"origin":"claude:session/b"})).contains("pass user_confirmed"));
    }

    #[test]
    fn an_import_without_rules_or_with_conflicts_asks_nobody() {
        let (from, to) = (store(), store());
        let fact = stored(&from.db, &rule("Oslo", json!({"type":"fact"})));
        shared(&from.db, &to.db);
        let mut input = json!({"name":"shared.json","apply":true});
        // Without the flag it stays the preview it is where no app asks.
        let preview = reply(import(&to.db, &input, Consent::App(None)));
        assert_eq!(preview, reply(import(&to.db, &input, Consent::Flag)));
        assert_eq!(preview["applied"], false);
        input["user_confirmed"] = json!(true);
        assert_eq!(
            reply(import(&to.db, &input, Consent::App(None)))["applied"],
            true
        );
        let edit = json!({"memory_id":fact,"type":"value","user_confirmed":true});
        reply(update(&from.db, &edit, Consent::Flag));
        shared(&from.db, &to.db);
        let blocked = reply(import(&to.db, &input, Consent::App(None)));
        assert_eq!(blocked["applied"], false, "{blocked}");
    }

    #[test]
    fn a_long_list_of_rules_is_cut_and_counted() {
        let s = store();
        let seen: BTreeMap<Uuid, Seen> = (0..RULES_LISTED + 3)
            .map(|n| {
                let id = stored(
                    &s.db,
                    &rule(
                        &format!("{n}{n}{n} wombat{n}"),
                        json!({"category":format!("c{n}"),"content":format!("quokka{n}")}),
                    ),
                );
                (
                    id,
                    Seen::now(&connect(&s.db).unwrap(), id).unwrap().unwrap(),
                )
            })
            .collect();
        let question = of_import("Import a.json", &BTreeMap::new(), &seen, Zone::Hosted).unwrap();
        assert!(
            question
                .text
                .starts_with("Import a.json, which adds 23 rules?")
        );
        assert!(
            question
                .text
                .ends_with(&format!("\n- and 3 more\n{TITLES_ONLY}")),
            "{}",
            question.text
        );
        assert_eq!(question.text.lines().count(), 2 + RULES_LISTED + 2);
    }

    #[test]
    fn the_question_shows_characters_that_hide_or_reorder_words() {
        let hidden = "a\u{202E}b\u{200B}c\u{E0041}d\u{7}e";
        assert_eq!(visible(hidden), "a<U+202E>b<U+200B>c<U+E0041>d<U+0007>e");
        let family =
            "\u{1F468}\u{200D}\u{1F469} \u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}";
        assert_eq!(visible(family), family);
    }
}
