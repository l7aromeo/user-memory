//! The question about a rule through the real binary: an app that can show
//! one, on the protocol version that carries it in the reply and on the
//! older one where the server sends it, with a store on this machine and
//! behind a memory server.

#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

#[path = "support/sandbox.rs"]
mod sandbox;
#[path = "support/time.rs"]
mod time;

use sandbox::Sandboxed;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread,
    time::Duration,
};
use tempfile::{TempDir, tempdir};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
/// Longer than the time in which a no counts as the app's own.
const READING: Duration = Duration::from_millis(400);
/// How long a test listens for a message that must not come.
const QUIET: Duration = Duration::from_millis(300);

/// Where the store is: on the app's machine, or behind a memory server.
struct Place {
    dir: TempDir,
    host: Option<(Child, String)>,
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Some((host, _)) = &mut self.host {
            let _ = host.kill();
            let _ = host.wait();
        }
    }
}

impl Place {
    fn local() -> Self {
        Self {
            dir: tempdir().unwrap(),
            host: None,
        }
    }

    fn served(env: &[(&str, &str)]) -> Self {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("token"), TOKEN).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path().join("token"), fs::Permissions::from_mode(0o600))
                .unwrap();
        }
        let mut host = Command::new(env!("CARGO_BIN_EXE_user-memory"))
            .args(["host", "--listen", "127.0.0.1:0", "--db"])
            .arg(dir.path().join("m.sqlite3"))
            .arg("--token-file")
            .arg(dir.path().join("token"))
            .sandboxed(dir.path())
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(host.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let url = line.trim().strip_prefix("Listening: ").unwrap().to_owned();
        Self {
            dir,
            host: Some((host, url)),
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("m.sqlite3")
    }

    /// The titles in force, sorted, each rule with `!`.
    fn holds(&self) -> Vec<String> {
        let conn = rusqlite::Connection::open(self.db()).unwrap();
        let mut titles: Vec<String> = conn
            .prepare("SELECT title,source='explicit' AND memory_type IN ('preference','constraint','value') FROM live_memories")
            .unwrap()
            .query_map([], |r| {
                let (title, rule): (String, bool) = (r.get(0)?, r.get(1)?);
                Ok(if rule { format!("{title}!") } else { title })
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        titles.sort();
        titles
    }
}

/// The protocol version an app speaks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Speaks {
    /// 2025-06-18, as Codex does: the server sends the question.
    Old,
    /// 2026-07-28, as Claude Code does: the reply is the question.
    New,
}

/// An app and the `serve` it started.
struct App {
    child: Child,
    input: Option<ChildStdin>,
    output: Receiver<Value>,
    speaks: Speaks,
    can: Value,
    next: u64,
    /// How long this app takes to answer a ping: its way to the server.
    way: Duration,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One question as it reached the app: what answers it, and its words.
struct Asked {
    /// The call's id on the new version, the question's own on the old.
    id: Value,
    text: String,
    state: Value,
}

impl App {
    fn start(place: &Place, speaks: Speaks) -> Self {
        Self::start_with(
            place,
            speaks,
            json!({"elicitation":{"form":{},"url":{}}}),
            &[],
        )
    }

    /// An app with the abilities `can`, whose `serve` gets `env` too.
    fn start_with(place: &Place, speaks: Speaks, can: Value, env: &[(&str, &str)]) -> Self {
        let mut serve = Command::new(env!("CARGO_BIN_EXE_user-memory"));
        serve.arg("serve").sandboxed(place.dir.path());
        match &place.host {
            Some((_, url)) => serve
                .env("USER_MEMORY_URL", url)
                .env("USER_MEMORY_TOKEN_FILE", place.dir.path().join("token")),
            None => serve.env("USER_MEMORY_DB", place.db()),
        };
        let mut child = serve
            .envs(env.iter().copied())
            .current_dir(place.dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (sender, output) = channel();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if sender.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut app = Self {
            input: child.stdin.take(),
            child,
            output,
            speaks,
            can: can.clone(),
            next: 0,
            way: Duration::ZERO,
        };
        let (method, params) = match speaks {
            Speaks::Old => (
                "initialize",
                json!({"protocolVersion":"2025-06-18","capabilities":can,"clientInfo":{"name":"test","version":"1"}}),
            ),
            Speaks::New => ("server/discover", json!({})),
        };
        let id = app.request(method, params);
        app.reply_to(&id);
        if speaks == Speaks::Old {
            app.send(json!({"method":"notifications/initialized"}));
        }
        app
    }

    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
        input.flush().unwrap();
    }

    fn request(&mut self, method: &str, mut params: Value) -> Value {
        self.next += 1;
        if self.speaks == Speaks::New {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientInfo":{"name":"test","version":"1"},
                "io.modelcontextprotocol/clientCapabilities":self.can});
        }
        self.send(json!({"id":self.next,"method":method,"params":params}));
        json!(self.next)
    }

    /// The next message, with a ping before it answered as every app does.
    fn next_message(&mut self) -> Value {
        loop {
            let message = self.output.recv_timeout(time::STUCK).unwrap();
            if message["method"] != "ping" {
                return message;
            }
            thread::sleep(self.way);
            self.send(json!({"id":message["id"],"result":{}}));
        }
    }

    /// The result of request `id`, which comes with no question before it.
    fn reply_to(&mut self, id: &Value) -> Value {
        let message = self.next_message();
        assert_eq!(&message["id"], id, "{message}");
        assert!(message.get("result").is_some(), "{message}");
        message["result"].clone()
    }

    fn start_call(&mut self, name: &str, arguments: &Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
    }

    /// `message` as a question, if it is one.
    fn question(message: &Value) -> Option<Asked> {
        let (params, state) = if message["method"] == "elicitation/create" {
            (&message["params"], Value::Null)
        } else if message["result"]["resultType"] == "input_required" {
            let ask = &message["result"]["inputRequests"]["rule"];
            assert_eq!(ask["method"], "elicitation/create", "{message}");
            (&ask["params"], message["result"]["requestState"].clone())
        } else {
            return None;
        };
        // Nothing to fill in: the app's own buttons answer.
        assert_eq!(
            params["requestedSchema"]["properties"],
            json!({}),
            "{message}"
        );
        Some(Asked {
            id: message["id"].clone(),
            text: params["message"].as_str().unwrap().to_owned(),
            state,
        })
    }

    fn asked(&mut self) -> Asked {
        let message = self.next_message();
        Self::question(&message).unwrap_or_else(|| panic!("nobody was asked: {message}"))
    }

    /// Answers `asked` about the call of `name` with `arguments`; the id
    /// the reply comes under, which is the call's own on the old version.
    fn answer(
        &mut self,
        asked: &Asked,
        action: &str,
        name: &str,
        arguments: &Value,
    ) -> Option<Value> {
        let mut result = json!({"action":action});
        if action == "accept" {
            result["content"] = json!({});
        }
        match self.speaks {
            Speaks::Old => {
                self.send(json!({"id":asked.id,"result":result}));
                None
            }
            Speaks::New => Some(self.request(
                "tools/call",
                json!({"name":name,"arguments":arguments,"requestState":asked.state,"inputResponses":{"rule":result}}),
            )),
        }
    }

    /// Calls `name` and answers each question with `action`, as a person
    /// who reads it does: what was asked, and the reply.
    fn call(&mut self, name: &str, arguments: &Value, action: &str) -> (Vec<String>, Value) {
        let mut id = self.start_call(name, arguments);
        let mut questions = Vec::new();
        loop {
            let message = self.next_message();
            if let Some(asked) = Self::question(&message) {
                thread::sleep(READING);
                if let Some(second) = self.answer(&asked, action, name, arguments) {
                    id = second;
                }
                questions.push(asked.text);
                continue;
            }
            assert_eq!(message["id"], id, "{message}");
            return (questions, said(&message["result"]));
        }
    }

    /// Calls `name`, which must ask nobody.
    fn unasked(&mut self, name: &str, arguments: &Value) -> Value {
        let (questions, reply) = self.call(name, arguments, "decline");
        assert!(questions.is_empty(), "{questions:?}");
        reply
    }

    fn silent(&self) {
        match self.output.recv_timeout(QUIET) {
            Err(RecvTimeoutError::Timeout) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// A tool result's text, read as JSON.
fn said(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str();
    serde_json::from_str(text.unwrap_or_else(|| panic!("{result}"))).unwrap()
}

/// A global rule; no `user_confirmed`, which an app that asks makes
/// needless.
fn rule(title: &str) -> Value {
    json!({"type":"preference","category":title,"title":title,"content":title,"scope":"global"})
}

fn note(title: &str) -> Value {
    json!({"type":"lesson","category":title,"title":title,"content":title,"scope":"project",
        "project":"acme","source":"observed","evidence":"seen"})
}

/// Stores `input` as an app that cannot ask does; its id.
fn stored(place: &Place, input: &Value) -> Value {
    let mut input = input.clone();
    input["user_confirmed"] = json!(true);
    let mut app = App::start_with(place, Speaks::Old, json!({}), &[]);
    let reply = app.unasked("record", &input);
    assert_eq!(reply["stored"], true, "{reply}");
    reply["id"].clone()
}

/// Runs `test` for each protocol version, on this machine's store and
/// behind a memory server.
fn everywhere(test: impl Fn(&Place, Speaks)) {
    for speaks in [Speaks::Old, Speaks::New] {
        for place in [Place::local(), Place::served(&[])] {
            eprintln!("{speaks:?}, served: {}", place.host.is_some());
            test(&place, speaks);
        }
    }
}

#[test]
fn only_a_yes_saves_a_rule() {
    everywhere(|place, speaks| {
        let mut app = App::start(place, speaks);
        let asks = ["Save as your rule for every project: Always use tabs?"];
        let tabs = rule("Always use tabs");
        let (asked, reply) = app.call("record", &tabs, "decline");
        assert_eq!(asked, asks);
        assert_eq!(
            reply,
            json!({"stored":false,"reason":"The user chose not to save this rule. Leave it unless they ask for it again."})
        );
        // The agent's word that they agreed changes nothing.
        let mut vouched = tabs.clone();
        vouched["user_confirmed"] = json!(true);
        let (asked, reply) = app.call("record", &vouched, "cancel");
        assert_eq!(asked, asks);
        assert_eq!(
            reply,
            json!({"stored":false,"reason":"Nobody answered, so nothing was saved. Tell the user, and record it when they say yes."})
        );
        assert!(place.holds().is_empty());
        // Neither answer used anything up: the same call asks again.
        let (asked, reply) = app.call("record", &tabs, "accept");
        assert_eq!(
            (asked.len(), &reply["stored"]),
            (1, &json!(true)),
            "{reply}"
        );
        assert_eq!(place.holds(), ["Always use tabs!"]);
    });
}

#[test]
fn notes_and_restatements_ask_nobody() {
    everywhere(|place, speaks| {
        let tabs = stored(place, &rule("Always use tabs"));
        let mut app = App::start(place, speaks);
        assert_eq!(
            app.unasked("record", &note("Tabs broke the YAML"))["stored"],
            true
        );
        let mut again = rule("Always use tabs");
        again["confirms"] = tabs;
        again["user_confirmed"] = json!(true);
        assert_eq!(app.unasked("record", &again)["confirmed"], true);
        // Refused, so there is nothing to ask about.
        let long = rule(&"t".repeat(121));
        assert_eq!(app.unasked("record", &long)["stored"], false);
    });
}

#[test]
fn every_other_way_to_touch_a_rule_asks_and_a_no_leaves_it() {
    everywhere(|place, speaks| {
        let tabs = stored(place, &rule("Always use tabs"));
        let mut lint = rule("Lint by hand");
        lint["until"] = json!({"text":"the linter is in"});
        let lint = stored(place, &lint);
        let before = place.holds();
        let mut app = App::start(place, speaks);
        let exported = app.unasked("export", &json!({"name":"shared.json"}));
        assert!(exported.get("error").is_none(), "{exported}");
        let calls = [
            (
                "update",
                json!({"memory_id":tabs,"title":"Tabs, but not in YAML"}),
                "Change your rule for every project: Tabs, but not in YAML?\nAlways use tabs\nTitle before: Always use tabs",
                json!({"updated":false,"reason":"The user chose not to change this rule. Leave it as it is unless they ask again."}),
                vec!["Lint by hand!", "Tabs, but not in YAML!"],
            ),
            (
                "update",
                json!({"memory_id":lint,"ended":"`just lint` passed."}),
                "End your rule for every project: Lint by hand?\nHolds: until an agent reports, with evidence, that the linter is in\nWhat the agent saw: `just lint` passed.",
                json!({"updated":false,"reason":"The user chose not to end this rule. It still holds: keep following it."}),
                vec!["Tabs, but not in YAML!"],
            ),
            (
                "import",
                json!({"name":"shared.json","apply":true,"on_conflict":"use-file"}),
                "Import shared.json, which changes your rule for every project: Always use tabs?\nTitle before: Tabs, but not in YAML",
                json!({"applied":false,"reason":"The user chose not to import this, so nothing was imported. Leave it unless they ask again."}),
                vec!["Always use tabs!"],
            ),
            (
                "forget",
                json!({"memory_id":tabs}),
                "Forget your rule for every project: Always use tabs?",
                json!({"deleted":false,"reason":"The user chose not to forget this, so nothing was deleted. Leave it unless they ask again."}),
                vec![],
            ),
        ];
        let mut held: Vec<String> = before;
        for (name, input, question, declined, after) in calls {
            let (asked, reply) = app.call(name, &input, "decline");
            assert_eq!(asked, [question]);
            assert_eq!(reply, declined);
            assert_eq!(place.holds(), held, "after a no to {name}");
            let (asked, reply) = app.call(name, &input, "accept");
            assert_eq!(asked, [question], "{reply}");
            assert!(
                reply.get("error").is_none() && reply.get("reason").is_none(),
                "{reply}"
            );
            assert_eq!(place.holds(), after, "after a yes to {name}: {reply}");
            held = after.into_iter().map(str::to_owned).collect();
        }
    });
}

#[test]
fn an_app_that_cannot_ask_goes_by_the_flag() {
    everywhere(|place, speaks| {
        for (can, title) in [
            (json!({}), "Always use tabs"),
            (json!({"elicitation":{"url":{}}}), "Sign every commit"),
        ] {
            let mut app = App::start_with(place, speaks, can, &[]);
            let mut input = rule(title);
            let reason = app.unasked("record", &input)["reason"].to_string();
            assert!(reason.contains("pass user_confirmed"), "{reason}");
            input["user_confirmed"] = json!(true);
            assert_eq!(app.unasked("record", &input)["stored"], true);
        }
        // One that names no mode has forms.
        let mut app = App::start_with(place, speaks, json!({"elicitation":{}}), &[]);
        assert_eq!(app.call("record", &rule("Ask first"), "decline").0.len(), 1);
    });
}

#[test]
fn each_answer_reaches_its_own_call_and_others_go_on_meanwhile() {
    everywhere(|place, speaks| {
        let mut app = App::start(place, speaks);
        let inputs = [rule("Always use tabs"), rule("Sign every commit")];
        let calls = [
            app.start_call("record", &inputs[0]),
            app.start_call("record", &inputs[1]),
        ];
        let mut open = [app.asked(), app.asked()];
        if !open[0].text.contains("tabs") {
            open.swap(0, 1);
        }
        // Both questions are open: a note is stored all the same.
        assert_eq!(
            app.unasked("record", &note("Tabs broke the YAML"))["stored"],
            true
        );
        thread::sleep(READING);
        for (at, action, stored) in [(1, "accept", true), (0, "decline", false)] {
            let id = app.answer(&open[at], action, "record", &inputs[at]);
            let reply = said(&app.reply_to(&id.unwrap_or_else(|| calls[at].clone())));
            assert_eq!(reply["stored"], stored, "{reply}");
        }
        assert_eq!(place.holds(), ["Sign every commit!", "Tabs broke the YAML"]);
    });
}

#[test]
fn a_yes_to_other_words_asks_again() {
    let place = Place::local();
    let mut app = App::start(&place, Speaks::New);
    app.start_call("record", &rule("Always use tabs"));
    let tabs = app.asked();
    let mut other = rule("Sign every commit");
    other["user_confirmed"] = json!(true);
    thread::sleep(READING);
    app.answer(&tabs, "accept", "record", &other);
    let asks = "Save as your rule for every project: Sign every commit?";
    assert_eq!(app.asked().text, asks);
    // Nor to a state this server did not write.
    for state in ["", "abc", "abc.def"].map(Value::from) {
        let forged = Asked {
            id: Value::Null,
            text: String::new(),
            state,
        };
        app.answer(&forged, "accept", "record", &other);
        assert_eq!(app.asked().text, asks);
    }
    // Nor does an answer in a form this server never asked for.
    for (state, answers) in [
        (tabs.state.clone(), json!({"rule":{"action":"yes"}})),
        (tabs.state.clone(), json!({"rule":true})),
    ] {
        let id = app.request(
            "tools/call",
            json!({"name":"record","arguments":rule("Always use tabs"),"requestState":state,"inputResponses":answers}),
        );
        assert_eq!(said(&app.reply_to(&id))["stored"], false);
    }
    assert!(place.holds().is_empty());
}

#[test]
fn a_question_nobody_answers_expires_and_a_late_yes_saves_nothing() {
    let wait = [("USER_MEMORY_ANSWER_WAIT_MS", "500")];
    for place in [Place::local(), Place::served(&wait)] {
        let can = json!({"elicitation":{"form":{}}});
        let mut app = App::start_with(&place, Speaks::Old, can, &wait);
        let tabs = rule("Always use tabs");
        let call = app.start_call("record", &tabs);
        let asked = app.asked();
        // The app is told to close the question, and the agent what to do.
        let (mut closed, mut reply) = (None, None);
        for _ in 0..2 {
            let message = app.next_message();
            if message["method"] == "notifications/cancelled" {
                closed = Some(message["params"]["requestId"].clone());
            } else {
                assert_eq!(message["id"], call, "{message}");
                reply = Some(said(&message["result"]));
            }
        }
        assert_eq!(closed.as_ref(), Some(&asked.id));
        let reason = reply.unwrap()["reason"].to_string();
        assert!(
            reason.starts_with("\"Nobody answered, so nothing was saved."),
            "{reason}"
        );
        app.answer(&asked, "accept", "record", &tabs);
        app.silent();
        assert!(place.holds().is_empty());
        assert_eq!(app.unasked("record", &note("Still here"))["stored"], true);
    }
}

#[test]
fn a_yes_after_the_call_was_cancelled_saves_nothing() {
    for place in [Place::local(), Place::served(&[])] {
        let mut app = App::start(&place, Speaks::Old);
        let tabs = rule("Always use tabs");
        let call = app.start_call("record", &tabs);
        let asked = app.asked();
        app.send(json!({"method":"notifications/cancelled","params":{"requestId":call}}));
        let closed = app.next_message();
        assert_eq!(closed["params"]["requestId"], asked.id, "{closed}");
        app.answer(&asked, "accept", "record", &tabs);
        assert_eq!(app.unasked("record", &note("Still here"))["stored"], true);
        assert_eq!(place.holds(), ["Still here"]);
    }
}

/// Codex with approval policy never answers for the user: no in its
/// sandbox, yes with full access. Neither is the user's, so the call goes
/// by `user_confirmed`, as where no app asks. Behind a memory server the
/// bridge tells, on the app's machine: that host measures nothing.
#[test]
fn an_answer_nobody_can_have_read_leaves_it_to_the_flag() {
    for speaks in [Speaks::Old, Speaks::New] {
        for place in [
            Place::local(),
            Place::served(&[("USER_MEMORY_READ_TIME_MS", "0")]),
        ] {
            eprintln!("{speaks:?}, served: {}", place.host.is_some());
            let mut app = App::start(&place, speaks);
            for (action, title) in [
                ("accept", "Always use tabs"),
                ("decline", "Sign every commit"),
            ] {
                let mut input = rule(title);
                assert_eq!(
                    at_once(&mut app, "record", &input, action),
                    json!({"stored":false,"reason":"This app can't show the user a question, so nothing was saved. If the user stated this rule themselves, call again with user_confirmed."}),
                    "{action}"
                );
                assert!(!place.holds().contains(&format!("{title}!")), "{action}");
                input["user_confirmed"] = json!(true);
                // Nobody is there, however soon the app says so.
                let reason = at_once(&mut app, "record", &input, "cancel")["reason"].to_string();
                assert!(reason.contains("Nobody answered"), "{reason}");
                assert!(!place.holds().contains(&format!("{title}!")), "{action}");
                assert_eq!(
                    at_once(&mut app, "record", &input, action)["stored"],
                    true,
                    "{action}"
                );
            }
            let id = stored(&place, &rule("Ask first"));
            for (name, input, reason) in [
                (
                    "update",
                    json!({"memory_id":id,"title":"Ask"}),
                    "nothing was changed. If the user asked for this change, call again with user_confirmed.",
                ),
                (
                    "forget",
                    json!({"memory_id":id}),
                    "nothing was deleted. If the user asked to forget this, call again with user_confirmed.",
                ),
            ] {
                let reply = at_once(&mut app, name, &input, "accept");
                assert_eq!(
                    reply["reason"],
                    format!("This app can't show the user a question, so {reason}")
                );
            }
            assert_eq!(
                place.holds(),
                ["Always use tabs!", "Ask first!", "Sign every commit!"]
            );
            // The same app, once it shows the question: the flag is nothing.
            let mut input = rule("Never push to main");
            input["user_confirmed"] = json!(true);
            assert_eq!(app.call("record", &input, "decline").1["stored"], false);
        }
    }
}

/// Calls `name` and answers its question before anyone can have read it.
fn at_once(app: &mut App, name: &str, input: &Value, action: &str) -> Value {
    let call = app.start_call(name, input);
    let asked = app.asked();
    let second = app.answer(&asked, action, name, input);
    said(&app.reply_to(&second.unwrap_or(call)))
}

/// An app far from its memory server, with no bridge that measures: the
/// way there and back is not the user's time.
#[test]
fn a_slow_way_to_the_app_is_no_time_to_read() {
    let place = Place::served(&[]);
    let mut app = App::start(&place, Speaks::Old);
    app.way = READING;
    let tabs = rule("Always use tabs");
    let call = app.start_call("record", &tabs);
    let asked = app.asked();
    thread::sleep(app.way);
    app.answer(&asked, "accept", "record", &tabs);
    let reason = said(&app.reply_to(&call))["reason"].to_string();
    assert!(reason.contains("This app can't show"), "{reason}");
    // A person's time on top of it is one.
    let call = app.start_call("record", &tabs);
    let asked = app.asked();
    thread::sleep(app.way + READING);
    app.answer(&asked, "accept", "record", &tabs);
    assert_eq!(said(&app.reply_to(&call))["stored"], true);
}

/// An app that goes away while its question is open leaves no server
/// behind, and nothing stored.
#[test]
fn a_session_that_ends_under_an_open_question_ends_the_server() {
    let place = Place::local();
    let mut app = App::start(&place, Speaks::Old);
    app.start_call("record", &rule("Always use tabs"));
    app.asked();
    drop(app.input.take());
    let child = &mut app.child;
    time::until("the server ends", || child.try_wait().unwrap().is_some());
    assert!(place.holds().is_empty());
}
