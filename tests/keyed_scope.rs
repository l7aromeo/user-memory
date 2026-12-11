//! A session loads only the projects it is keyed to: its folder's, the
//! folders its `.user-memory` lists and the projects its conversation links
//! (#361). A step in another repository loads nothing; the repositories its
//! steps work in are kept only to place their paths for `path` targets
//! (#326). Through the real binary.

#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;
#[path = "support/session.rs"]
mod session;
use session::Serve;
#[path = "support/time.rs"]
mod time;
use time::HOOK_ROOM;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::{TempDir, tempdir};

/// A sandboxed home holding a workspace folder that is no repository, its
/// sessions starting there.
struct Home {
    dir: TempDir,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            dir: tempdir().unwrap(),
        };
        fs::create_dir(home.work()).unwrap();
        fs::write(home.path().join("gitconfig"), "").unwrap();
        home
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The workspace, which holds the repositories.
    fn work(&self) -> PathBuf {
        self.path().join("work")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_user-memory"));
        command
            .args(args)
            .current_dir(self.work())
            .sandboxed(self.path())
            .env("USER_MEMORY_DB", self.path().join("memory.sqlite3"))
            .env("GIT_CEILING_DIRECTORIES", self.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.path().join("gitconfig"))
            .env(HOOK_ROOM.0, HOOK_ROOM.1);
        command
    }

    /// A git repository `name` in the workspace, with `remote` as its
    /// origin when given.
    fn repository(&self, name: &str, remote: Option<&str>) -> PathBuf {
        let repo = self.work().join(name);
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join("src/lib.rs"), "").unwrap();
        let mut steps = vec![vec!["init", "-q"]];
        if let Some(remote) = remote {
            steps.push(vec!["remote", "add", "origin", remote]);
        }
        for args in steps {
            let status = Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", self.path().join("gitconfig"))
                .status()
                .unwrap();
            assert!(status.success());
        }
        repo
    }

    /// Records a memory of `project`'s; returns its id.
    fn record(&self, title: &str, project: &str) -> String {
        self.record_with(title, &["--scope", "project", "--project", project])
    }

    /// Records a memory with `args` after its title and content; returns
    /// its id.
    fn record_with(&self, title: &str, args: &[&str]) -> String {
        let mut all = vec![
            "record",
            "--type",
            "procedure",
            "--category",
            "build",
            "--title",
            title,
            "--content",
            title,
        ];
        all.extend(args);
        let out = self.command(&all).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let out: Value = serde_json::from_slice(&out.stdout).unwrap();
        out["id"].as_str().unwrap().to_owned()
    }

    /// Runs `subcommand` for `client` with `payload` on stdin; its stdout.
    fn hook(&self, subcommand: &str, client: &str, payload: &Value) -> String {
        self.hook_in(&self.work(), subcommand, client, payload)
    }

    /// [`Home::hook`] run from `folder`.
    fn hook_in(&self, folder: &Path, subcommand: &str, client: &str, payload: &Value) -> String {
        let mut child = self
            .command(&[subcommand, "--client", client])
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let out = time::finish(child, subcommand);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// Starts Claude Code's `session` in the workspace; what it printed.
    fn start(&self, session: &str, source: &str) -> String {
        self.hook(
            "session-start",
            "claude",
            &json!({"session_id": session, "cwd": self.work(), "hook_event_name": "SessionStart", "source": source}),
        )
    }

    /// Starts Claude Code's `session` in `folder`; what it printed.
    fn start_in(&self, folder: &Path, session: &str) -> String {
        self.hook_in(
            folder,
            "session-start",
            "claude",
            &json!({"session_id": session, "cwd": folder, "hook_event_name": "SessionStart", "source": "startup"}),
        )
    }

    /// Calls `tool` with `input` from `cwd` in Claude Code's `session`;
    /// what it pushed.
    fn call(&self, session: &str, cwd: &Path, tool: &str, input: Value) -> String {
        let out = self.hook(
            "post-tool-use",
            "claude",
            &json!({"session_id": session, "cwd": cwd, "hook_event_name": "PostToolUse",
                    "tool_name": tool, "tool_input": input, "tool_response": {}}),
        );
        context(&out)
    }

    /// Runs `command` from `cwd` in Claude Code's `session`; what it pushed.
    fn run(&self, session: &str, cwd: &Path, command: &str) -> String {
        self.call(session, cwd, "Bash", json!({"command": command}))
    }

    /// What the pre-tool hook printed for `command`, run from `cwd` in
    /// Claude Code's `session`: empty unless it held the command back.
    fn before(&self, session: &str, cwd: &Path, command: &str) -> String {
        self.hook_in(
            cwd,
            "pre-tool-use",
            "claude",
            &json!({"session_id": session, "cwd": cwd, "hook_event_name": "PreToolUse",
                    "tool_name": "Bash", "tool_input": {"command": command}}),
        )
    }

    /// Links `projects` in Claude Code's `session`, as its agent would.
    fn link(&self, session: &str, projects: &[&str]) {
        let mut serve = Serve::spawn(self.command(&["serve"]));
        serve.call(
            "link",
            json!({"origin": format!("claude:session/{session}"), "projects": projects}),
        );
        serve.close();
    }

    /// The file `session` keeps beside its snapshot with `extension`.
    fn session_file(&self, session: &str, extension: &str) -> PathBuf {
        let state = sandbox::recall_state(self.path(), "claude", session);
        state.with_extension(extension)
    }

    /// The top folders of the checkouts `session`'s steps worked in, as its
    /// recall state keeps them to place their paths.
    fn worked_roots(&self, session: &str) -> Vec<String> {
        let conn =
            rusqlite::Connection::open(sandbox::recall_state(self.path(), "claude", session))
                .unwrap();
        let mut statement = conn
            .prepare("SELECT root FROM worked_roots WHERE stepped = 1 ORDER BY seq")
            .unwrap();
        statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// What the next prompt of `session` told the agent.
    fn prompt(&self, session: &str) -> String {
        self.prompt_in(&self.work(), session)
    }

    /// [`Home::prompt`] from `folder`.
    fn prompt_in(&self, folder: &Path, session: &str) -> String {
        let out = self.hook_in(
            folder,
            "prompt-submit",
            "claude",
            &json!({"session_id": session, "cwd": folder, "hook_event_name": "UserPromptSubmit", "prompt": "Go on."}),
        );
        context(&out)
    }
}

/// The text a hook's reply adds to the agent's context; empty for none.
fn context(out: &str) -> String {
    if out.is_empty() {
        return String::new();
    }
    let out: Value = serde_json::from_str(out).unwrap();
    out["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The leave line of a project a release before #361 loaded because a
/// step worked in its repository.
const LEFT_WORKED_IN: &str = "(worked in; link it to keep it)";

/// A tool step that works in the checkout given, in session `s1`.
type Step = fn(&Home, &Path);

// A file read, a command naming a path, a `git -C`, a `cd` or a Codex
// command's folder in another repository loads nothing: no project joins
// at the next prompt, none of its memories comes, and a resume names none.
#[test]
fn a_step_in_another_repository_loads_nothing() {
    let steps: [(&str, Step); 5] = [
        ("a file read", |home, api| {
            home.call(
                "s1",
                &home.work(),
                "Read",
                json!({"file_path": api.join("src/lib.rs")}),
            );
        }),
        ("a path named", |home, api| {
            home.run(
                "s1",
                &home.work(),
                &format!("ls {}", api.join("src").display()),
            );
        }),
        ("git -C", |home, _| {
            home.run("s1", &home.work(), "git -C api log --oneline -3");
        }),
        ("cd", |home, _| {
            home.run("s1", &home.work(), "cd api && cargo test");
        }),
        ("a Codex command's folder", |home, api| {
            home.hook(
                "post-tool-use",
                "codex",
                &json!({"session_id": "s1", "cwd": api, "hook_event_name": "PostToolUse",
                        "tool_name": "Bash", "tool_input": {"command": "cargo test"}, "tool_response": ""}),
            );
        }),
    ];
    for (step, take) in steps {
        let home = Home::new();
        let api = home.repository("api", Some("git@github.com:acme/api.git"));
        let id = home.record("Run the api's contract tests", "github.com/acme/api");
        let codex = step.starts_with("a Codex");
        let client = if codex { "codex" } else { "claude" };
        home.hook(
            "session-start",
            client,
            &json!({"session_id": "s1", "cwd": home.work(), "hook_event_name": "SessionStart", "source": "startup"}),
        );
        take(&home, &api);
        let out = home.hook(
            "prompt-submit",
            client,
            &json!({"session_id": "s1", "cwd": home.work(), "hook_event_name": "UserPromptSubmit", "prompt": "Go on."}),
        );
        assert!(!out.contains("Projects changed"), "{step}: {out}");
        assert!(!out.contains(&id[..8]), "{step}: {out}");
        if !codex {
            let resumed = home.start("s1", "resume");
            assert!(resumed.contains("No project: "), "{step}: {resumed}");
        }
    }
}

// The issue's case: after one step in another repository, a command in the
// session's own repository is not held back for that repository's memory.
#[test]
fn a_memory_of_a_repository_a_step_worked_in_holds_no_command() {
    let home = Home::new();
    let web = home.repository("web", Some("https://github.com/acme/web"));
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    home.record_with(
        "Run cargo test with API_FEATURES=full in the api repository",
        &[
            "--scope",
            "project",
            "--project",
            "github.com/acme/api",
            "--applies-to-command",
            "cargo test",
        ],
    );
    home.start_in(&web, "s1");
    assert_eq!(home.before("s1", &web, "cargo test"), "");
    home.run("s1", &web, &format!("ls {}", api.join("src").display()));
    let told = home.prompt_in(&web, "s1");
    assert_eq!(home.before("s1", &web, "cargo test"), "", "{told}");
}

// S1, S2, S3 and S5: a command works where its `git -C`, its `cd` (until
// its subshell ends) and its paths take it; those checkouts are kept to
// place their paths, and none loads.
#[test]
fn a_command_works_where_its_git_c_cd_and_paths_take_it() {
    for (line, names) in [
        ("git -C api log --oneline -3", &["api"][..]),
        ("cd web && npm test", &["web"][..]),
        ("(cd web; make) && cargo test", &["web"][..]),
        ("cat api/README.md web/README.md", &["api", "web"][..]),
        ("pushd web && popd && ls", &["web"][..]),
    ] {
        let home = Home::new();
        home.repository("api", Some("git@github.com:acme/api.git"));
        home.repository("web", Some("https://github.com/acme/web"));
        home.start("s1", "startup");
        home.run("s1", &home.work(), line);
        let roots = home.worked_roots("s1");
        let worked: Vec<&str> = roots
            .iter()
            .map(|root| Path::new(root).file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(worked, names, "{line}");
        assert!(!home.prompt("s1").contains("Projects changed"), "{line}");
    }
}

// S10: a session in one repository places the paths in it from its first
// step, and another it works in beside it loads nothing; S13: quoted text
// names no folder.
#[test]
fn a_session_in_a_repository_places_its_paths_and_loads_none_beside_it() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    home.repository("web", Some("https://github.com/acme/web"));
    let sources = home.record_with(
        "Keep the api's sources documented",
        &[
            "--scope",
            "project",
            "--project",
            "github.com/acme/api",
            "--applies-to-path",
            "src/",
        ],
    );
    home.start_in(&api, "s1");
    // P1: the session's own repository places its paths from its first
    // step.
    let read = home.call(
        "s1",
        &api,
        "Read",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    assert!(read.contains(&sources[..8]), "{read}");
    home.run("s1", &api, "printf 'cd ../web\\n' > x.sh");
    assert!(
        home.worked_roots("s1")
            .iter()
            .all(|root| !root.ends_with("web")),
        "quoted text names no folder"
    );
    home.run("s1", &api, "git -C ../web diff");
    assert!(
        home.worked_roots("s1")
            .iter()
            .any(|root| root.ends_with("web"))
    );
    let told = home.prompt_in(&api, "s1");
    assert!(!told.contains("Projects changed"), "{told}");
}

// A linked repository's `path` target holds on a step's paths in it, once
// the next prompt has placed its checkout; an unlinked one beside it,
// worked in the same way, brings nothing.
#[test]
fn a_linked_repositorys_path_target_holds_and_an_unlinked_ones_does_not() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    let web = home.repository("web", Some("https://github.com/acme/web"));
    let target = |project: &str| {
        home.record_with(
            &format!("Keep the sources of {project} documented"),
            &[
                "--scope",
                "project",
                "--project",
                project,
                "--applies-to-path",
                "src/",
            ],
        )
    };
    let linked = target("github.com/acme/api");
    let unlinked = target("github.com/acme/web");
    home.start("s1", "startup");
    home.link("s1", &["github.com/acme/api"]);
    for repo in [&api, &web] {
        home.call(
            "s1",
            &home.work(),
            "Read",
            json!({"file_path": repo.join("src/lib.rs")}),
        );
    }
    let told = home.prompt("s1");
    assert!(
        told.contains("Projects changed: + github.com/acme/api (linked)"),
        "{told}"
    );
    assert!(!told.contains("github.com/acme/web"), "{told}");
    let in_api = home.call(
        "s1",
        &home.work(),
        "Edit",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    assert!(in_api.contains(&linked[..8]), "{in_api}");
    let in_web = home.call(
        "s1",
        &home.work(),
        "Edit",
        json!({"file_path": web.join("src/lib.rs")}),
    );
    assert!(!in_web.contains(&unlinked[..8]), "{in_web}");
}

/// Makes `session`'s snapshot and scope file hold `key` as a release before
/// #361 wrote them for a repository a step worked in, with `unloaded` more
/// counted.
fn loaded_as_worked_in(home: &Home, session: &str, key: &str, unloaded: usize) {
    let snapshot = home.session_file(session, "json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
    let projects = saved["projects"].as_array_mut().unwrap();
    projects.retain(|p| p["key"] != key);
    projects.push(json!({"key": key, "source": "worked in"}));
    saved["unloaded"] = json!(unloaded);
    fs::write(&snapshot, saved.to_string()).unwrap();
    let scope = home.session_file(session, "scope");
    let mut keys: Vec<String> = fs::read_to_string(&scope)
        .unwrap()
        .lines()
        .filter(|k| !k.is_empty() && *k != key)
        .map(str::to_owned)
        .collect();
    keys.push(key.to_owned());
    fs::write(&scope, keys.join("\n")).unwrap();
}

// A session open across the upgrade, which a step loaded a repository in:
// its next prompt drops the project, says how to keep it, and its scope
// file no longer holds it; the prompt after says nothing more.
#[test]
fn a_project_a_step_loaded_before_the_upgrade_leaves_at_the_next_prompt() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    home.start("s1", "startup");
    home.call(
        "s1",
        &home.work(),
        "Read",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    home.prompt("s1");
    loaded_as_worked_in(&home, "s1", "github.com/acme/api", 2);
    let told = home.prompt("s1");
    assert!(
        told.contains(&format!(
            "Projects changed: - github.com/acme/api {LEFT_WORKED_IN}"
        )),
        "{told}"
    );
    let scope = fs::read_to_string(home.session_file("s1", "scope")).unwrap();
    assert!(!scope.contains("github.com/acme/api"), "{scope}");
    assert!(!home.prompt("s1").contains("Projects changed"));
}

// A project such a session also links keeps its link's source: it stays
// loaded, with no line about it.
#[test]
fn a_project_loaded_by_a_step_and_linked_stays_linked_after_the_upgrade() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    home.start("s1", "startup");
    home.call(
        "s1",
        &home.work(),
        "Read",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    home.prompt("s1");
    loaded_as_worked_in(&home, "s1", "github.com/acme/api", 0);
    home.link("s1", &["github.com/acme/api"]);
    let told = home.prompt("s1");
    assert!(!told.contains("github.com/acme/api"), "{told}");
    let saved: Value =
        serde_json::from_slice(&fs::read(home.session_file("s1", "json")).unwrap()).unwrap();
    assert_eq!(
        saved["projects"],
        json!([{"key": "github.com/acme/api", "source": "linked"}]),
        "{saved}"
    );
    let scope = fs::read_to_string(home.session_file("s1", "scope")).unwrap();
    assert!(scope.contains("github.com/acme/api"), "{scope}");
}

// The path base (#326): until the next prompt resolves a repository a step
// works in, only a global memory's path target is on its paths; once it
// has, its project's are too. A path in no repository takes none, and a
// path after a `cd` is read from where its command runs.
#[test]
fn a_path_target_holds_in_its_projects_repository_once_it_is_resolved() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    fs::create_dir_all(api.join("docs")).unwrap();
    fs::write(api.join("docs/guide.md"), "").unwrap();
    // The workspace lists `api`, so its memories are in the scope from the
    // start while its checkout is not resolved.
    fs::write(home.work().join(".user-memory"), "@api\n").unwrap();
    let global = home.record_with(
        "Keep the sources formatted",
        &["--scope", "global", "--applies-to-path", "src/"],
    );
    let own = home.record_with(
        "Keep the api's sources documented",
        &[
            "--scope",
            "project",
            "--project",
            "github.com/acme/api",
            "--applies-to-path",
            "src/",
        ],
    );
    let guide = home.record_with(
        "Check the guide's links",
        &[
            "--scope",
            "project",
            "--project",
            "github.com/acme/api",
            "--applies-to-path",
            "docs/",
        ],
    );
    let start = home.start("s1", "startup");
    assert!(
        start.contains("listed in .user-memory: github.com/acme/api"),
        "{start}"
    );
    let file = api.join("src/lib.rs");
    let first = home.call("s1", &home.work(), "Read", json!({"file_path": file}));
    assert!(first.contains(&global[..8]), "{first}");
    assert!(!first.contains(&own[..8]), "{first}");
    home.prompt("s1");
    let after = home.call("s1", &home.work(), "Edit", json!({"file_path": file}));
    assert!(after.contains(&own[..8]), "{after}");
    // P6: `docs/guide.md` is read in `api`, after the `cd`.
    let docs = home.run("s1", &home.work(), "cd api && sed -n 1,5p docs/guide.md");
    assert!(docs.contains(&guide[..8]), "{docs}");
    // P5 and P7: `src/x.rs` in the workspace is in no repository.
    fs::create_dir_all(home.work().join("src")).unwrap();
    let outside = home.run("s1", &home.work(), "cat src/x.rs && cd api");
    assert!(!outside.contains(&global[..8]), "{outside}");
}
