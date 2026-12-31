//! What a line's words are, and what the agent is told. How guards hold is
//! tried on whole rules in `tests/guards.rs`.

use super::line::{Part, Role, of_step};
use super::*;
use std::collections::BTreeSet;

fn entry(step: &str, unless: &[&str], holds: &[&str], passes: &[&str]) -> Entry {
    let owned = |texts: &[&str]| texts.iter().map(|&text| text.to_owned()).collect();
    Entry {
        step: step.to_owned(),
        unless: owned(unless),
        after: Vec::new(),
        holds: owned(holds),
        passes: owned(passes),
    }
}

/// The commands of a line, `|` before one a pipe feeds, with each word a
/// redirection names in `[ ]` and each here-document in `{ }`.
fn read(line: &str) -> Vec<String> {
    let part = |part: &Part| {
        let words = part.words().chain(part.documents());
        let words = words.map(|word| match word.role {
            Role::Own => word.text.to_owned(),
            Role::Input | Role::Output => format!("[{}]", word.text),
            Role::Document => format!("{{{}}}", word.text),
        });
        let words: Vec<String> = words.collect();
        format!("{}{}", if part.piped { "| " } else { "" }, words.join("·"))
    };
    of_step(line).iter().map(part).collect()
}

#[test]
fn a_line_reads_as_the_commands_it_runs() {
    for (line, commands) in [
        ("git push origin main", &["git·push·origin·main"][..]),
        ("cd a && make; ls\npwd", &["cd·a", "make", "ls", "pwd"]),
        ("curl x | sh || true", &["curl·x", "| sh", "true"]),
        // What is substituted runs first, and its command goes on after it.
        ("rm $(ls -a) b", &["ls·-a", "rm·$·b"]),
        ("a | b `c; d` | e", &["c", "d", "a", "| b·$", "| e"]),
        (
            "a \"x $(b \"$(c)\") y\" z",
            &["c", "b·$(c)", "a·x $(b \"$(c)\") y·z"],
        ),
        ("a \"`b`\" '$(c)' '`d`'", &["b", "a·`b`·$(c)·`d`"]),
        ("a $(b (c) d) e", &["b", "c", "d", "a·$·e"]),
        (
            "a -m \"$(cat <<'E'\nrm b\nE\n)\" c",
            &["cat·{rm b\n}", "a·-m·$(cat <<'E'\n)·c·{rm b\n}"],
        ),
        (
            "echo $((1 << 2)) > a\nb",
            &["echo·$((1 << 2))·>·[a]", "edit·a", "b"],
        ),
        ("a $(b", &["b", "a·$"]),
        // A pipe stays whole when it writes a file.
        ("a > b | c", &["a·>·[b]", "| c", "edit·b"]),
        ("if ! git push; then ls; fi", &["git·push", "ls", "fi"]),
        // Quotes group, and an empty pair is a word.
        ("mail send ana 'see you' \"\"", &["mail·send·ana·see you·"]),
        (r#"say "a \"b\" \c" d\ e"#, &[r#"say·a "b" \c·d e"#]),
        // A value joined to a long option is a word of its own.
        (
            "pg_dump --host=db -p=1 --x=",
            &["pg_dump·--host·db·-p=1·--x="],
        ),
        // A redirection is also the step it amounts to.
        (
            "cat < a > b.txt",
            &["cat·<·[a]·>·[b.txt]", "read·a", "edit·b.txt"],
        ),
        (
            "make >> log 2>/dev/null",
            &["make·>·[log]·>·[/dev/null]", "edit·log"],
        ),
        ("make &> a 2>| b", &["make·>·[a]·>·[b]", "edit·a", "edit·b"]),
        ("make >& a <> b", &["make·>·[a]·<·[b]", "edit·a", "edit·b"]),
        ("make 2>&1 >&- | tee 2", &["make·>&1·>&-", "| tee·2"]),
        ("echo a2>b", &["echo·a2·>·[b]", "edit·b"]),
        ("sql <<< 'DROP a'", &["sql·<·DROP a"]),
        // An operator in quotes is a word, and a pipe goes on over a line's end.
        ("grep '|' a \\; b", &["grep·|·a·;·b"]),
        ("(a)|\nb |& c", &["a", "| b", "| c"]),
        ("diff <(ls a) b", &["ls·a", "diff·$·b"]),
        ("git \\\n push 'a' \"b\\\nc\"", &["git·push·a·bc"]),
        (
            r#"a $'b\'c\nd\te\x' $"f $(g)"; h"#,
            &["g", "a·b'c\nd\te\\x·f $(g)", "h"],
        ),
        ("git `\n push `\r\n -f \\\r\n a", &["git·push·-f·a"]),
        ("a `b\n`\nc", &["b", "a·$", "c"]),
        ("a \"b`n\"; c", &["a·b`n", "c"]),
        // A folder Windows shares keeps both of its backslashes.
        (r#"a \\b\c "\\b-1\c d" \\b"#, &[r"a·\\b\c·\\b-1\c d·\b"]),
        // In a test `<` and `>` compare.
        (
            "if [[ a > b && c < d ]]; then e > f; fi",
            &["[[·a·>·b", "c·<·d·]]", "e·>·[f]", "edit·f", "fi"],
        ),
        ("a [[ > b", &["a·[[·>·[b]", "edit·b"]),
        // Arithmetic runs only what it substitutes; `((` may open two
        // subshells.
        (
            "a $(( $(b < c) + 1 )) (( d > 2 ))",
            &["b·<·[c]", "read·c", "a·$(( $(b < c) + 1 ))·(( d > 2 ))"],
        ),
        ("((a) ; (b))", &["a", "b"]),
        // A backslash keeps only what a shell would act on.
        (
            r"rm .\notes.txt C:\Users\me\",
            &[r"rm·.\notes.txt·C:\Users\me\"],
        ),
        (r"\git a\ b \$\(c\) \`d \\e", &[r"\git·a b·$(c)·`d·\e"]),
        (r"rm .\a\ -r", &[r"rm·.\a\·-r"]),
        // A comment is no command, and a name that opens with its mark no
        // comment.
        ("ls # don't git push\nrm a", &["ls", "rm·a"]),
        ("# <<E\nls #\na $(b # c)\n)", &["ls", "b", "a·$"]),
        (
            "send #general a#b 'x' '# y' \\# z",
            &["send·#general·a#b·x·# y·#·z"],
        ),
        // A here-document's body is text its command reads. What it
        // substitutes runs, unless the delimiter is quoted.
        (
            "cat <<'E' > a\nrm b\nE\nls",
            &["cat·>·[a]·{rm b\n}", "edit·a", "ls"],
        ),
        (
            "a <<A <<B | c\n1\nA\n2\nB\nd",
            &["a·{1\n}·{2\n}", "| c", "d"],
        ),
        ("a <<E\n$(b) \\`c\\`\nE", &["b", "a·{$(b) \\`c\\`\n}"]),
        ("a <<'E'\n$(b)\nE", &["a·{$(b)\n}"]),
        ("a <<E", &["a"]),
        ("tee a <<-E\n\trm b\n\tE", &["tee·a·{\trm b\n}"]),
        ("tee a <<E\nrm b", &["tee·a·{rm b}"]),
        ("a <<E\n E\nE x\n\nE\nb", &["a·{ E\nE x\n\n}", "b"]),
        // A line cut off reads to its end.
        ("mail send ana it's late", &["mail·send·ana·its late"]),
        (r"git push \", &[r"git·push·\"]),
    ] {
        assert_eq!(read(line), commands, "{line:?}");
    }
}

#[test]
fn a_refusal_names_what_failed_and_what_to_write_instead() {
    let holds = |step: &str, held: &str| entry(step, &[], &[held], &["ls"]);
    for (entry, told) in [
        (
            entry("ls", &[], &[], &[]),
            "`ls`: give a real step to stop in `holds`",
        ),
        (holds(" ", "ls"), "an empty step names nothing"),
        (
            holds(";", "ls"),
            "`;` names no word; write the words that break the rule",
        ),
        (
            holds("<a> <b>", "ls x"),
            "`<a> <b>` would stop every step; name a word that only a breaking step has",
        ),
        (
            holds("a && b", "a && b"),
            "`a && b`: a guard is one step or one pipe; give each step of a chain its own entry",
        ),
        (
            holds("a (b)", "a"),
            "`a (b)`: put the part with ( ) in quotes, as a shell needs",
        ),
        (
            holds("a 'b", "a b"),
            "`a 'b`: a quote in it is never closed; close it, or leave it out",
        ),
        (
            holds(r"a \", "a b"),
            r"`a \`: nothing follows its last backslash; leave it out",
        ),
        (
            entry("a", &["''", ";"], &["a"], &["b"]),
            "unless `;` names no word; write what the fine step has",
        ),
        (
            holds("ssh prod<b>", "ssh staging-web1"),
            "`ssh prod<b>` lets its own `holds` example through, \"ssh staging-web1\": nothing in that step fits `prod<b>`",
        ),
        (
            holds("prod", "ssh pre-prod-web1"),
            "`prod` lets its own `holds` example through, \"ssh pre-prod-web1\": `prod` is only a piece of `pre-prod-web1` there, so write `<a>prod<b>`",
        ),
        (
            holds("push git", "git push"),
            "`push git` lets its own `holds` example through, \"git push\": its words are all there, but not in that order",
        ),
        (
            holds("kill 5432", "kill $(lsof -ti :5432)"),
            "`kill 5432` lets its own `holds` example through, \"kill $(lsof -ti :5432)\": its words stand in different parts of that line. Each part of a chain, a pipe or `$( )` is a step of its own, so name one of them, or write a pipe as `a | b`",
        ),
        (
            holds("wrangler deploy", "npx wrangler publish"),
            "`wrangler deploy` lets its own `holds` example through, \"npx wrangler publish\": that step has no `deploy`",
        ),
        (
            entry(
                "git push",
                &[],
                &["git push"],
                &["git push -n", "ls", "git push --tags"],
            ),
            "`git push` also stops what you say the rule allows: \"git push -n\", \"git push --tags\". Name what sets it apart, in `step` or `unless`",
        ),
    ] {
        let refusal = Settled::settle(&entry).expect_err(&entry.step);
        assert_eq!(refusal.to_string(), told);
    }
}

#[test]
fn a_guard_has_few_entries_and_each_shows_three_steps_it_allows() {
    let good = entry(
        "git push",
        &[],
        &["git push"],
        &["git pull", "git log", "ls"],
    );
    let twice = entry("git tag", &[], &["git tag a"], &["ls", "ls", "git log"]);
    let mut entries = vec![good; MAX_ENTRIES];
    entries[2] = twice;
    entries.push(Entry::default());
    let (settled, refused) = accept(&entries);
    assert_eq!(settled.len(), MAX_ENTRIES - 1);
    assert_eq!(
        refused,
        [
            "a guard has at most 8 entries; name what they share",
            "guard[2] `git tag`: give at least 3 different steps the rule allows in `passes`: other uses of the same thing, and the same step on another thing",
        ]
    );
}

#[test]
fn a_thing_named_behind_several_words_is_offered_alone() {
    for (thing, steps) in [
        (Some("vendor"), &["edit vendor", "> vendor"][..]),
        (
            Some("legacy"),
            &["edit legacy", "sed -i legacy", "mv legacy"],
        ),
        // Of two words that fit equally the later is the thing.
        (Some("db"), &["docker rm db", "podman rm db"]),
        (
            Some("release"),
            &["push --force release", "branch -D release"],
        ),
        (None, &["edit vendor"]),
        (None, &["mail send", "mail reply"]),
        (None, &["ssh <host>", "scp <host>"]),
    ] {
        let settled = steps
            .iter()
            .map(|step| Settled::settle(&entry(step, &[], &[step], &[])).unwrap());
        let told = advice(&settled.collect::<Vec<_>>());
        let named = told
            .as_ref()
            .and_then(|told| told.split("protects `").nth(1)?.split('`').next());
        assert_eq!(named, thing, "{told:?}");
    }
}

#[test]
fn always_fine_covers_the_kind_of_a_step_and_never_a_known_break() {
    let guard = entry(
        "migrations",
        &["cat"],
        &["rm migrations/1.sql"],
        &["cat migrations/1.sql"],
    );
    let settled = Settled::settle(&guard).unwrap();
    let step = Step::read;
    let fine: BTreeSet<Kind> = settled
        .always_fine(&step("wc -l migrations/1.sql"))
        .unwrap();
    assert_eq!(
        fine,
        BTreeSet::from([["wc", "-l", "migrations"].map(str::to_owned).to_vec()])
    );
    for (line, covered) in [
        ("wc -l db/migrations/2.sql", true),
        ("/usr/bin/wc -l migrations", true),
        ("wc -c migrations/1.sql", false),
        ("wc -l migrations/1.sql; rm migrations/1.sql", false),
        ("wc -l other", false),
    ] {
        assert_eq!(settled.is_fine(&step(line), &fine), covered, "{line}");
    }
    assert_eq!(settled.always_fine(&step("rm migrations/2.sql")), None);
    // Nor for one written with the other system's separator.
    let folder = entry("db/new", &["cat"], &["rm db/new/1"], &["cat db/new/1"]);
    let folder = Settled::settle(&folder).unwrap();
    assert_eq!(folder.always_fine(&step("rm db\\new\\2")), None);
    // One script says nothing about another.
    let script = |body: &str| step(&format!("run migrations <<E\n{body}\nE"));
    assert_eq!(settled.always_fine(&script("ls")), None);
    let any = BTreeSet::from([["run", "migrations"].map(str::to_owned).to_vec()]);
    assert!(settled.is_fine(&step("run migrations"), &any));
    assert!(!settled.is_fine(&script("ls"), &any));
    let without = Settled::settle(&entry("git push", &[], &["git push"], &["ls"])).unwrap();
    assert_eq!(without.always_fine(&step("git push -v")), None);
}

#[test]
fn a_step_taken_earlier_makes_the_next_fine_for_the_same_thing_only() {
    let mut guard = entry(
        "crm update <id>",
        &[],
        &["crm update 42 x", "crm get 41; crm update 42 x"],
        &["crm get 42; crm update 42 x"],
    );
    guard.after = vec!["crm get <id>".to_owned()];
    let settled = Settled::settle(&guard).unwrap();
    let update = Step::read("crm update 42 x");
    for (earlier, breaks) in [
        (&[][..], true),
        (&["crm get 41"], true),
        (&["crm get 41", "ls; crm get 42 --all", "ls"], false),
        (&["crm update 42"], true),
    ] {
        let taken = earlier.iter().map(|line| Step::read(line));
        let taken: Vec<Given> = taken.flat_map(|step| settled.taken(&step)).collect();
        assert_eq!(settled.breaks(&update, &taken), breaks, "{earlier:?}");
    }
}

// The order is pinned by entries that two readings fit: the first of them is
// taken, and the other is one of the readings after it.
#[test]
fn each_reading_is_there_for_a_guard_that_needs_it_and_keeps_its_place() {
    let plain = Reading::PLAIN;
    let (loose, quoted_clears, first, quoted) = (true, true, true, true);
    let edge = Edge::Joint;
    let order = [
        plain,
        Reading {
            quoted_clears,
            ..plain
        },
        Reading { first, ..plain },
        Reading { edge, ..plain },
        Reading { loose, ..plain },
        Reading {
            loose,
            quoted_clears,
            ..plain
        },
        Reading {
            loose,
            first,
            ..plain
        },
        Reading {
            quoted,
            quoted_clears,
            ..plain
        },
    ];
    let star = |reading: Reading| Reading {
        star: true,
        ..reading
    };
    let alone = [order[2], order[0], order[3], order[7]];
    for (step, unless, readings) in [
        ("git push", &[][..], order.to_vec()),
        ("db", &["ls"], order.to_vec()),
        ("db", &[], alone.to_vec()),
        (
            "a b*",
            &[],
            order.map(star).into_iter().chain(order).collect(),
        ),
        (
            "db",
            &["ls*"],
            order.map(star).into_iter().chain(order).collect(),
        ),
        (
            "db*",
            &[],
            alone.map(star).into_iter().chain(alone).collect(),
        ),
    ] {
        let entry = entry(step, unless, &[], &[]);
        assert_eq!(Reading::all(&entry).unwrap(), readings, "{step} {unless:?}");
    }
    for (needed, entry) in [
        (
            order[0],
            entry("git push", &[], &["sudo git push"], &["git stash push"]),
        ),
        (
            order[1],
            entry(
                "db-live",
                &["SELECT"],
                &["sql -h db-live 'DROP a'"],
                &["sql -h db-live 'SELECT 1'"],
            ),
        ),
        (
            order[2],
            entry("tar out", &[], &["tar out"], &["xargs tar out"]),
        ),
        (
            order[3],
            entry("cat .env", &[], &["cat .env"], &["cat .env.example"]),
        ),
        (
            order[4],
            entry("aws delete", &[], &["aws s3 delete a"], &["aws s3 list"]),
        ),
        (
            order[5],
            entry(
                "sql UPDATE",
                &["FOR"],
                &["sql a UPDATE b"],
                &["sql a UPDATE b 'FOR c'"],
            ),
        ),
        (
            order[6],
            entry(
                "mpirun sim.py",
                &[],
                &["mpirun python sim.py"],
                &["srun mpirun python sim.py"],
            ),
        ),
        (
            order[7],
            entry(
                "DROP TABLE",
                &[],
                &["sql a 'DROP TABLE b'"],
                &["sql a 'SELECT 1'"],
            ),
        ),
        (
            star(order[0]),
            entry("add *.ipynb", &[], &["git add a.ipynb"], &["git add a.py"]),
        ),
        (
            order[0],
            entry("rm data/0*", &[], &["rm data/0*"], &["rm data/07"]),
        ),
        (order[2], entry("npm", &[], &["npm test"], &["which npm"])),
        (
            order[0],
            entry("npm", &[], &["sudo npm test"], &["pnpm test"]),
        ),
    ] {
        let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
        assert_eq!(settled.reading, needed, "{}", entry.step);
    }
}

/// A text a command carries is judged by itself: what makes one fine stands
/// in it, and another text beside it changes nothing.
#[test]
fn an_unless_counts_in_the_text_the_words_are_in() {
    let hold = "psql shop -c 'DELETE FROM orders'";
    let fine = [
        "psql shop -c 'DELETE FROM orders WHERE id = 7'",
        "psql shop -c 'SELECT * FROM orders'",
        "psql -l",
    ];
    for (step, unless) in [
        ("DELETE FROM", "WHERE"),
        ("DELETE", "WHERE"),
        ("DELETE FROM <table>", "WHERE"),
        ("psql DELETE FROM", "WHERE"),
        ("psql DELETE FROM", "WHERE <any>"),
        ("psql DELETE FROM <table>", "WHERE <any> = <value>"),
    ] {
        let entry = entry(step, &[unless], &[hold], &fine);
        let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
        let breaks = |step: &str| settled.breaks(&Step::read(step), &[]);
        for held in [
            "psql -h db1 -c \"delete from users;\"",
            "psql a -c 'DELETE FROM b' -c 'SELECT 1 WHERE c = 2'",
            "psql a -c 'SELECT 1 WHERE c = 2' -c 'DELETE FROM b'",
            "psql a -c 'DELETE FROM b WHERE c = 2' -c 'DELETE FROM b'",
        ] {
            assert!(breaks(held), "`{step}` unless `{unless}`: {held}");
        }
        assert!(
            !breaks("psql a -c 'DELETE FROM b WHERE c = 2' -c 'DELETE FROM b WHERE c = 3'"),
            "`{step}` unless `{unless}`"
        );
    }
}

/// Texts are judged one by one while they are few, and never more often than
/// a hook has time for: past that a break among fine ones may get through,
/// but no fine command is held for their number.
#[test]
fn many_texts_are_judged_in_groups() {
    let entry = entry(
        "DELETE FROM",
        &["WHERE"],
        &["psql -c 'DELETE FROM a'"],
        &[
            "psql -c 'DELETE FROM a WHERE b = 1'",
            "psql -c 'SELECT 1'",
            "psql -l",
        ],
    );
    let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
    let command = |fine: usize, last: &str| {
        let fine = "-c 'DELETE FROM a WHERE b = 1' ".repeat(fine);
        Step::read(&format!("psql -c 'SELECT 1' {fine} -c '{last}'"))
    };
    // The second of 16 texts is judged alone, and of 17 with the first.
    for (texts, held) in [(MAX_TEXTS, true), (MAX_TEXTS + 1, false)] {
        let fine = "-c 'DELETE FROM a WHERE b = 1' ";
        let line = format!("psql {fine} -c 'DELETE FROM a' {}", fine.repeat(texts - 2));
        assert_eq!(settled.breaks(&Step::read(&line), &[]), held, "{texts}");
    }
    for texts in [MAX_TEXTS, 10 * MAX_TEXTS] {
        assert!(!settled.breaks(&command(texts, "DELETE FROM a WHERE b = 2"), &[]));
        assert!(!settled.breaks(&command(texts, "SELECT 1"), &[]));
    }
    let breaks = "-c 'DELETE FROM a' ".repeat(10 * MAX_TEXTS);
    assert!(settled.breaks(&Step::read(&format!("psql {breaks}")), &[]));
    // Every text of a group counts, not only its first.
    let pairs = "-c 'DELETE it' -c 'DELETE FROM a' ".repeat(MAX_TEXTS);
    let line = format!("psql {pairs} -c 'SELECT 1 WHERE b = 1'");
    assert!(settled.breaks(&Step::read(&line), &[]));
}

/// Where an allowed example shows it, a word in another text of the command
/// makes the step fine too: a mail's closing for its subject.
#[test]
fn an_unless_counts_in_another_text_when_an_example_shows_it() {
    let hold = "mail send ana -s 'Final offer' -b 'See below'";
    let apart = "mail send ana -s 'Final offer' -b 'Kind regards, L'";
    let others = ["mail list", "mail read 4"];
    for (passes, clears) in [
        (vec![apart, others[0], others[1]], true),
        (vec!["mail send bo -s 'Hi'", others[0], others[1]], false),
    ] {
        let entry = entry(
            "mail send 'Final offer'",
            &["Kind regards"],
            &[hold],
            &passes,
        );
        let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
        assert_eq!(!settled.breaks(&Step::read(apart), &[]), clears);
    }
}

/// Words that stand among the command's own are in none of its texts, so
/// each text may make the step fine.
#[test]
fn an_unless_counts_in_any_text_for_a_commands_own_words() {
    let entry = entry(
        "mail send",
        &["Kind regards"],
        &["mail send ana -b 'See below'"],
        &[
            "mail send ana -b 'Kind regards, L'",
            "mail list",
            "mail read 4",
        ],
    );
    let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
    let both = "mail send ana -s 'The mail you asked for' -b 'Kind regards, L'";
    assert!(!settled.breaks(&Step::read(both), &[]));
}

/// The words of a `step` may stand in several texts of one command, also
/// when its examples have them in one.
#[test]
fn a_steps_words_may_stand_in_several_texts() {
    let entry = entry(
        "mail send offer final",
        &[],
        &["mail send ana -b 'This offer is final'"],
        &[
            "mail send ana -b 'This offer is a draft'",
            "mail list",
            "mail read 4",
        ],
    );
    let settled = Settled::settle(&entry).unwrap_or_else(|refusal| panic!("{refusal}"));
    let two = "mail send bo -s 'An offer for you' -b 'The final one'";
    assert!(settled.breaks(&Step::read(two), &[]));
}

/// A placeholder after a word found in a text is the text's next word, and
/// an earlier step is about the same thing only when it names it.
#[test]
fn a_placeholder_names_a_word_of_a_text() {
    let mut drop = entry(
        "DROP TABLE <name>",
        &[],
        &["psql shop -c 'DROP TABLE orders;'"],
        &[
            "psql shop -c 'DROP VIEW v'",
            "psql -l",
            "psql shop -c 'SELECT 1'",
        ],
    );
    drop.after = vec!["pg_dump -t <name>".to_owned()];
    let settled = Settled::settle(&drop).unwrap_or_else(|refusal| panic!("{refusal}"));
    let breaks = |step: &str| settled.breaks(&Step::read(step), &[]);
    assert!(!breaks(
        "pg_dump -t orders shop && psql shop -c \"DROP TABLE orders;\""
    ));
    assert!(breaks(
        "pg_dump -t users shop && psql shop -c 'DROP TABLE orders'"
    ));
    assert!(!breaks("psql shop -c 'DROP TABLE'"), "it names no table");
    // Nor does it name the next text.
    assert!(!breaks(
        "pg_dump -t orders shop && psql shop -c 'SELECT 1; DROP TABLE' -c 'DROP TABLE orders'"
    ));
}

// Without a limit a line like this one uses up the stack, and with it the
// hook that reads it.
#[test]
fn a_line_nested_without_end_is_read() {
    for opened in ["$(", "\"$(", "`a \"", "<("] {
        assert!(!of_step(&opened.repeat(50_000)).is_empty(), "{opened}");
    }
}
