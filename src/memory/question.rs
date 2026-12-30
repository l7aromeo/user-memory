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
    Memory, TITLE_LIMIT, clean, read::standing_rule, schema::get, until::Zone, write::is_live,
};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use uuid::Uuid;

/// Whose word lets a write touch a rule.
#[derive(Clone, Copy)]
pub enum Consent<'a> {
    /// The call's own `user_confirmed`: the command line, and an app that
    /// cannot ask.
    Flag,
    /// The user's answer in the app: the digest of the question they said
    /// yes to, or `None` before they were asked.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no tool call passes the app's answer yet")
    )]
    App(Option<&'a str>),
}

impl Consent<'_> {
    /// Whether the app asks the user, so a rule needs no `user_confirmed`.
    pub(super) fn asks(self) -> bool {
        matches!(self, Self::App(_))
    }

    /// Whether the user said yes to exactly this question.
    pub(super) fn covers(self, question: &Question) -> bool {
        match self {
            Self::Flag => true,
            Self::App(yes) => yes == Some(question.digest.as_str()),
        }
    }
}

/// What to ask the user, and what a yes to it covers.
#[derive(Debug, PartialEq, Eq)]
pub struct Question {
    /// The words shown to the user.
    pub text: String,
    /// The SHA-256 of [`text`](Self::text) and of each rule changed or
    /// ended as it was: a yes counts for nothing else, and not once one of
    /// those rules has changed.
    pub digest: String,
}

/// What a write came to.
#[derive(Debug)]
pub enum Outcome {
    /// It is done or refused, as the reply says.
    Reply(Value),
    /// Nothing was stored: ask the user, then make the same call again.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "no tool call shows the question yet")
    )]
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
    let touched: Vec<_> = before
        .iter()
        .filter(|seen| standing_rule(&seen.memory))
        .map(|seen| {
            json!([
                seen.memory.id,
                seen.memory.memory_type,
                seen.in_force,
                seen.shown(),
                seen.memory.until
            ])
        })
        .collect();
    let digest = crate::setup::sha256(json!([text, touched]).to_string().as_bytes());
    Ok(Some(Question { text, digest }))
}

/// The question's words: the one place that decides what the user reads.
/// The first line is the whole question; the lines after it give the rule
/// in full and what it replaces.
fn wording(after: &Seen, was: Option<&Seen>, ended: &[&Seen], zone: Zone) -> String {
    let rule = &after.memory;
    if !standing_rule(rule) {
        let [first, others @ ..] = ended else {
            return String::new();
        };
        let mut lines = match others {
            [] => vec![
                format!(
                    "End your rule for {}: {}?",
                    place(&first.memory),
                    title(&first.memory)
                ),
                visible(&first.memory.content),
            ],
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
    let mut lines = vec![format!("{ask} for {}: {}?", place(rule), title(rule))];
    if rule.content != rule.title {
        lines.push(visible(&rule.content));
    }
    lines.extend(notes(rule, zone));
    if let Some(was) = was {
        lines.extend(earlier(&was.memory, rule, zone));
    }
    match ended {
        [] => {}
        [one] => lines.push(format!("Replaces your rule: {}", title(&one.memory))),
        several => {
            lines.push(format!("Replaces {} of your rules:", several.len()));
            lines.extend(
                several
                    .iter()
                    .map(|seen| format!("- {}", title(&seen.memory))),
            );
        }
    }
    lines.join("\n")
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
        write::{record_with, update_with},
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
            (json!({"type":"fact"}), "End your rule for every project: Always use tabs?\nAlways use tabs, in every file.\nIt would stay as a note (fact): Always use tabs".to_owned()),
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

    #[test]
    fn the_question_shows_characters_that_hide_or_reorder_words() {
        let hidden = "a\u{202E}b\u{200B}c\u{E0041}d\u{7}e";
        assert_eq!(visible(hidden), "a<U+202E>b<U+200B>c<U+E0041>d<U+0007>e");
        let family =
            "\u{1F468}\u{200D}\u{1F469} \u{645}\u{6CC}\u{200C}\u{62E}\u{648}\u{627}\u{647}\u{645}";
        assert_eq!(visible(family), family);
    }
}
