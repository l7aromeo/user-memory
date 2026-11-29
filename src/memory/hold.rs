//! What the pre-tool hook says when it holds a shell command back (#118):
//! the passages whose anchors the command names, shown before it runs as
//! the reason of a deny, labelled by whose word they are, with the way on:
//! run the same command again, which is not held again.
//!
//! On a memory server's store the hook reads no text: a hold shows the line
//! a push there shows, the memory's title from the connector and its mark,
//! or its id alone when the title does not come in time.
//!
//! A deny is the only text a client puts in front of the agent before a
//! command runs (a pre-tool hook's added context arrives after the tool's
//! result), so the reason says it is deliberate: Claude Code shows it as
//! "PreToolUse:Bash hook error: <reason>", and Codex as "Command blocked by
//! PreToolUse hook: <reason>. Command: <command>".

use super::{
    delivery::{Error, View},
    ids::SHORT_ID,
    matcher::Matched,
    push::{self, Labelled, POINTER, Voice, labelled},
};
use crate::remote::titles::channel::Titles;
use rusqlite::Connection;
use std::time::Instant;

/// The most passages one hold shows, strongest first; the others it
/// matched are pushed after the command runs. Measured by #125 at 1,000
/// memories: showing 5 costs 0.01 of anchored recall against no cap, 3
/// would cost 0.08, and dropping the rest rather than pushing them 0.10.
pub(crate) const HOLD_PER_EVENT: usize = 5;

/// The most characters a hold's reason holds: [`HOLD_PER_EVENT`] passages
/// of 400 characters, the most a push shows of one, with their ids and
/// marks.
pub(crate) const HOLD_CHARS: usize = 2_000;

/// The most holding matches a hook reads the text of: twice
/// [`HOLD_PER_EVENT`], so where some may not hold (an observation about
/// the user) the next can take their place, while a command that many
/// passages name never makes the hook read them all.
pub(crate) const HOLD_READ: usize = 2 * HOLD_PER_EVENT;

/// Opens a hold that shows several passages.
const SEVERAL: &str = "Held back once by user-memory to show what matches this command before it runs (not an error, and not the user's refusal):";

/// Ends a hold that shows several passages, of which an agent's note.
const WEIGH: &str = "An agent's note is not the user's rule: weigh it. ";

/// Ends every hold that shows several passages.
const AGAIN: &str =
    "If the command keeps to them, run the same command again; it will not be held again.";

/// Ends a hold on a server's store that names one memory.
const AGAIN_ONE: &str =
    "If the command keeps to it, run the same command again; it will not be held again.";

/// One passage, or one memory on a server's store, a hold may show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    /// The memory's id.
    pub(crate) id: String,
    /// The key it is held once by: the passage's slot, or on a server's
    /// store the key of a line that names its memory, whichever passage
    /// matched.
    pub(crate) passage: i64,
    pub(crate) shown: Shown,
}

/// What a hold shows of a memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    /// The passage, from this machine's store.
    Passage(Labelled),
    /// A server's line for the memory ([`push::titled`]), or its id alone
    /// ([`POINTER`]), whose voice is then unknown.
    Named { voice: Option<Voice>, line: String },
}

impl Held {
    /// Whose word the memory is, when the hold knows.
    fn voice(&self) -> Option<Voice> {
        match &self.shown {
            Shown::Passage(shown) => Some(shown.voice),
            Shown::Named { voice, .. } => *voice,
        }
    }

    /// The characters its line takes in a hold of several passages, its
    /// line break included: what it costs in [`HOLD_CHARS`].
    pub(crate) fn chars(&self) -> usize {
        self.line().chars().count() + 1
    }

    fn short(&self) -> &str {
        self.id.get(..SHORT_ID).unwrap_or(&self.id)
    }

    fn line(&self) -> String {
        match &self.shown {
            Shown::Passage(shown) => format!(
                "- {} {}{}",
                self.short(),
                push::mark(shown.voice),
                shown.passage
            ),
            Shown::Named { line, .. } => line.clone(),
        }
    }
}

/// The passages of `holding`, matches of `view` strongest first, that may
/// hold a command back, read from the store `conn` until `deadline`: a
/// memory gone, an inference, an observation about the user or a passage
/// no longer on its text has none.
pub(crate) fn lines(
    conn: &Connection,
    view: &View,
    holding: &[&Matched],
    deadline: Instant,
) -> Result<Vec<Held>, Error> {
    let mut held = Vec::with_capacity(holding.len());
    for matched in holding {
        if Instant::now() >= deadline {
            break;
        }
        let id = view.id(matched.memory)?.to_owned();
        if let Some(shown) = labelled(conn, &id, matched)?
            && shown.voice.holds()
        {
            held.push(Held {
                id,
                passage: matched.slot,
                shown: Shown::Passage(shown),
            });
        }
    }
    Ok(held)
}

/// The memories of `holding`, matches of `view` strongest first, one each,
/// that may hold a command back on a server's store, from the connector's
/// `titles`, each held once by the key `named`: a memory gone from the
/// titles, an inference and an observation about the user have none. With
/// no titles each is named by its id alone.
pub(crate) fn served(
    view: &View,
    holding: &[&Matched],
    titles: Option<&Titles>,
    named: i64,
) -> Result<Vec<Held>, Error> {
    let mut held = Vec::with_capacity(holding.len());
    for matched in holding {
        let id = view.id(matched.memory)?.to_owned();
        let short = id.get(..SHORT_ID).unwrap_or(&id);
        let shown = match titles {
            Some(titles) => {
                let Some(title) = titles.get(&id) else {
                    continue;
                };
                let Some(voice) = push::served_voice(&title.source, &title.memory_type)
                    .filter(|voice| voice.holds())
                else {
                    continue;
                };
                Shown::Named {
                    voice: Some(voice),
                    line: push::titled(short, push::mark(voice), &title.title),
                }
            }
            None => Shown::Named {
                voice: None,
                line: format!("- {short} {POINTER}"),
            },
        };
        held.push(Held {
            id,
            passage: named,
            shown,
        });
    }
    Ok(held)
}

/// The characters a hold of several passages takes beside their lines:
/// its opening and closing sentences.
pub(crate) fn frame_chars() -> usize {
    SEVERAL.chars().count() + 1 + WEIGH.chars().count() + AGAIN.chars().count()
}

/// A hold's reason for `held`, at least one passage: one passage in a
/// sentence of its own, several, or any on a server's store, as lines under
/// one opening.
pub(crate) fn reason(held: &[&Held]) -> String {
    if let [one] = held
        && let Shown::Passage(shown) = &one.shown
    {
        return single(one, shown);
    }
    let mut text = SEVERAL.to_owned();
    for one in held {
        text.push('\n');
        text.push_str(&one.line());
    }
    text.push('\n');
    if held.iter().any(|one| one.voice() == Some(Voice::Note)) {
        text.push_str(WEIGH);
    }
    text.push_str(if held.len() == 1 { AGAIN_ONE } else { AGAIN });
    text
}

/// A hold of one passage, `shown`, worded as #118 decided.
fn single(held: &Held, shown: &Labelled) -> String {
    let rest = if shown.partial {
        ", read it for the rest."
    } else {
        ""
    };
    let passage = &shown.passage;
    let short = held.short();
    match shown.voice {
        Voice::Note => format!(
            "Held back once by user-memory to show an agent's note before this runs (not an error, not the user's refusal, and not the user's rule: weigh it): {passage} ({short}{rest}) If it does not apply here, run the same command again; it will not be held again."
        ),
        _ => format!(
            "Held back once by user-memory to show {whose} before this runs (not an error, and not the user's refusal): {passage} ({short}{rest}) If the command keeps to it, run the same command again; it will not be held again.",
            whose = lowercase_first(&shown.label),
        ),
    }
}

/// `label` with its first letter lowercase, as it reads inside a sentence:
/// "The user's rule" becomes "the user's rule".
fn lowercase_first(label: &str) -> String {
    let mut chars = label.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(voice: Voice, label: &str, passage: &str, partial: bool) -> Held {
        Held {
            id: "e0000001-0000-4000-8000-000000000001".to_owned(),
            passage: 1,
            shown: Shown::Passage(Labelled {
                voice,
                label: label.to_owned(),
                passage: passage.to_owned(),
                partial,
            }),
        }
    }

    #[test]
    fn one_passage_reads_as_the_issue_words_it_by_whose_word_it_is() {
        let note = held(
            Voice::Note,
            "An agent's note from an earlier session (lesson)",
            "Never delete another session's lock file in a chained command. …",
            true,
        );
        assert_eq!(
            reason(&[&note]),
            "Held back once by user-memory to show an agent's note before this runs (not an error, not the user's refusal, and not the user's rule: weigh it): Never delete another session's lock file in a chained command. … (e0000001, read it for the rest.) If it does not apply here, run the same command again; it will not be held again."
        );
        let rule = held(
            Voice::Rule,
            "The user's rule",
            "Push, publish and tag only on the user's go-ahead.",
            false,
        );
        assert_eq!(
            reason(&[&rule]),
            "Held back once by user-memory to show the user's rule before this runs (not an error, and not the user's refusal): Push, publish and tag only on the user's go-ahead. (e0000001) If the command keeps to it, run the same command again; it will not be held again."
        );
        let decision = held(Voice::User, "The user's decision", "Ship from main.", false);
        assert!(
            reason(&[&decision]).starts_with(
                "Held back once by user-memory to show the user's decision before this runs"
            ),
            "{}",
            reason(&[&decision])
        );
    }

    fn named(voice: Option<Voice>, line: &str) -> Held {
        Held {
            id: "e0000002-0000-4000-8000-000000000002".to_owned(),
            passage: -2,
            shown: Shown::Named {
                voice,
                line: line.to_owned(),
            },
        }
    }

    /// On a server's store every hold is lines under one opening, even of
    /// one memory, whose end then says "it"; an agent's note is to be
    /// weighed, and a memory named by its id alone, whose voice the hook
    /// doesn't know, is not.
    #[test]
    fn a_server_s_hold_names_its_memories_as_lines() {
        let note = named(
            Some(Voice::Note),
            "- e0000002 An agent's note: \"Tag on release\"; if it applies, read it first",
        );
        assert_eq!(
            reason(&[&note]),
            format!(
                "{SEVERAL}\n- e0000002 An agent's note: \"Tag on release\"; if it applies, read it first\n{WEIGH}{AGAIN_ONE}"
            )
        );
        let pointer = named(
            None,
            "- e0000002 matches this step; if it applies, read it first",
        );
        assert_eq!(
            reason(&[&pointer]),
            format!(
                "{SEVERAL}\n- e0000002 matches this step; if it applies, read it first\n{AGAIN_ONE}"
            )
        );
        let rule = named(
            Some(Voice::User),
            "- e0000002 \"Tag on a go-ahead\"; if it applies, read it first",
        );
        let both = reason(&[&rule, &pointer]);
        assert!(!both.contains(WEIGH) && both.ends_with(AGAIN), "{both}");
        assert_eq!(
            both.chars().count(),
            SEVERAL.chars().count() + 1 + rule.chars() + pointer.chars() + AGAIN.chars().count()
        );
    }

    /// A server's titles give each memory a hold the push's line: the
    /// user's own memory and an agent's note hold, and an agent's note of a
    /// rule's type, an inference and a memory gone from the titles don't.
    /// With no titles each memory is named by its id alone.
    #[test]
    fn a_server_s_titles_say_which_memories_hold() {
        use crate::memory::{
            delivery::{DeliveryIndex, Source, SourceRow},
            index::stems::{Field, Stems},
            matcher::{Action, Kind, Window},
        };
        use crate::remote::titles::channel::Named;
        const A: &str = "e0000001-0000-4000-8000-000000000001";
        let row = |slot, words: &str, anchors: &[&str]| SourceRow {
            slot,
            start: 0,
            length: 40,
            stems: Stems::new()
                .all(words)
                .into_iter()
                .map(|s| (s, Field::Body))
                .collect(),
            anchors: anchors.iter().map(|a| (*a).to_owned()).collect(),
        };
        let source = Source {
            id: A.to_owned(),
            rows: vec![row(0, "", &[]), row(1, "cargo publish", &["cargo publish"])],
        };
        let index = DeliveryIndex::read(DeliveryIndex::write(&[source]).unwrap()).unwrap();
        let view = View::new(index, None).unwrap();
        let mut window = Window::default();
        window.push(&Action {
            kind: Kind::Command,
            text: "cargo publish".to_owned(),
            failed: false,
        });
        let found = view.rank(&window).unwrap();
        let holding: Vec<&Matched> = found.iter().collect();
        assert_eq!(holding.len(), 1);
        let shown = |titles: Option<&Titles>| -> Vec<Shown> {
            served(&view, &holding, titles, -2)
                .unwrap()
                .into_iter()
                .map(|held| {
                    assert_eq!((held.id.as_str(), held.passage), (A, -2));
                    held.shown
                })
                .collect()
        };
        let title = |source: &str, memory_type: &str| {
            Titles::of([(
                A.to_owned(),
                Named {
                    title: "Publish  with\ncargo".to_owned(),
                    source: source.to_owned(),
                    memory_type: memory_type.to_owned(),
                },
            )])
        };
        assert_eq!(
            shown(Some(&title("explicit", "preference"))),
            [Shown::Named {
                voice: Some(Voice::User),
                line: r#"- e0000001 "Publish with cargo"; if it applies, read it first"#.to_owned(),
            }]
        );
        assert_eq!(
            shown(Some(&title("observed", "lesson"))),
            [Shown::Named {
                voice: Some(Voice::Note),
                line: r#"- e0000001 An agent's note: "Publish with cargo"; if it applies, read it first"#
                    .to_owned(),
            }]
        );
        assert_eq!(shown(Some(&title("observed", "preference"))), []);
        assert_eq!(shown(Some(&title("inferred", "fact"))), []);
        assert_eq!(shown(Some(&Titles::of([]))), []);
        assert_eq!(
            shown(None),
            [Shown::Named {
                voice: None,
                line: format!("- e0000001 {POINTER}"),
            }]
        );
    }

    #[test]
    fn several_passages_are_lines_and_an_agents_note_is_to_be_weighed() {
        let rule = held(
            Voice::Rule,
            "The user's rule",
            "Tag only on a go-ahead.",
            false,
        );
        let note = held(
            Voice::Note,
            "An agent's note from an earlier session (fact)",
            "The release script tags as it runs.",
            false,
        );
        let text = reason(&[&rule, &note]);
        assert_eq!(
            text,
            format!(
                "{SEVERAL}\n- e0000001 Tag only on a go-ahead.\n- e0000001 An agent's note: The release script tags as it runs.\n{WEIGH}{AGAIN}"
            )
        );
        let rules = reason(&[&rule, &rule]);
        assert!(!rules.contains(WEIGH), "{rules}");
        assert!(rules.ends_with(AGAIN), "{rules}");
        // What a line costs is what it takes in the reason.
        assert_eq!(
            text.chars().count(),
            frame_chars() + rule.chars() + note.chars()
        );
    }
}
