//! A session's scope follows the repositories its steps work in (#326),
//! through the real binary: a step in another repository queues its
//! checkout, and the next prompt joins its project, says so in the notice
//! and brings its memories.

#![allow(
    clippy::unwrap_used,
    reason = "integration tests may unwrap: a failed unwrap is a failed test"
)]

#[path = "support/sandbox.rs"]
mod sandbox;
use sandbox::Sandboxed;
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

// S4: a file read in another repository joins its project at the next
// prompt, with the notice line and its memories, and the session keeps it.
#[test]
fn a_file_read_in_another_repository_joins_its_project_at_the_next_prompt() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    let id = home.record("Run the api's contract tests", "github.com/acme/api");
    let start = home.start("s1", "startup");
    assert!(start.contains("No project: this folder"), "{start}");
    home.call(
        "s1",
        &home.work(),
        "Read",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    let told = home.prompt("s1");
    assert!(
        told.contains("Projects changed: + github.com/acme/api (worked in)"),
        "{told}"
    );
    assert!(told.contains(&id[..8]), "{told}");
    // A later prompt has nothing new, and a resume names the project.
    let again = home.prompt("s1");
    assert!(!again.contains("Projects changed"), "{again}");
    let resumed = home.start("s1", "resume");
    assert!(
        resumed.contains("worked in: github.com/acme/api"),
        "{resumed}"
    );
}

// S15: a Codex command's folder is its `workdir`, which Codex 0.166 and
// later give as the payload's `cwd`.
#[test]
fn a_codex_command_in_another_repository_joins_its_project() {
    let home = Home::new();
    let api = home.repository("api", Some("https://github.com/acme/api"));
    home.hook(
        "session-start",
        "codex",
        &json!({"session_id": "c1", "cwd": home.work(), "hook_event_name": "SessionStart", "source": "startup"}),
    );
    home.hook(
        "post-tool-use",
        "codex",
        &json!({"session_id": "c1", "cwd": api, "hook_event_name": "PostToolUse",
                "tool_name": "Bash", "tool_input": {"command": "cargo test"}, "tool_response": ""}),
    );
    let out = home.hook(
        "prompt-submit",
        "codex",
        &json!({"session_id": "c1", "cwd": home.work(), "hook_event_name": "UserPromptSubmit", "prompt": "Go on."}),
    );
    assert!(
        out.contains("Projects changed: + github.com/acme/api (worked in)"),
        "{out}"
    );
}

// S6, S7 and S9: a folder in no repository, a repository with no project,
// and the home folder join nothing.
#[test]
fn a_step_outside_a_repository_or_in_one_with_no_project_joins_nothing() {
    let home = Home::new();
    let scratch = home.repository("scratch", None);
    home.start("s1", "startup");
    home.call("s1", &home.work(), "Bash", json!({"command": "rg TODO"}));
    home.call("s1", &scratch, "Bash", json!({"command": "git status"}));
    fs::write(home.path().join(".zshrc"), "").unwrap();
    home.call(
        "s1",
        &home.work(),
        "Read",
        json!({"file_path": home.path().join(".zshrc")}),
    );
    let told = home.prompt("s1");
    assert!(!told.contains("Projects changed"), "{told}");
}

// S16: past eight repositories worked in, the rest don't join and are
// counted, with the way to load one.
#[test]
fn past_eight_repositories_worked_in_the_rest_are_counted() {
    let home = Home::new();
    home.start("s1", "startup");
    let mut repositories = Vec::new();
    for n in 0..11 {
        let name = format!("r{n:02}");
        repositories.push(home.repository(&name, Some(&format!("https://github.com/acme/{name}"))));
    }
    for repository in &repositories {
        home.call(
            "s1",
            &home.work(),
            "Read",
            json!({"file_path": repository.join("src/lib.rs")}),
        );
    }
    // Eight resolve at a time: the first prompt joins eight, the next
    // resolves the rest and counts them.
    let first = home.prompt("s1");
    let joined: Vec<&str> = first.matches("(worked in)").collect();
    assert_eq!(joined.len(), 8, "{first}");
    assert!(
        first.contains("+ github.com/acme/r00 (worked in)"),
        "{first}"
    );
    assert!(
        first.contains("+ github.com/acme/r07 (worked in)"),
        "{first}"
    );
    let second = home.prompt("s1");
    assert!(
        second.contains(
            "Projects changed: 3 more repositories worked in not loaded; link one to load it"
        ),
        "{second}"
    );
    assert!(!second.contains("acme/r08"), "{second}");
}

// A repository removed since a step worked in it leaves the scope.
#[test]
fn a_repository_worked_in_and_removed_leaves_the_scope() {
    let home = Home::new();
    let api = home.repository("api", Some("git@github.com:acme/api.git"));
    home.start("s1", "startup");
    home.call(
        "s1",
        &home.work(),
        "Read",
        json!({"file_path": api.join("src/lib.rs")}),
    );
    assert!(
        home.prompt("s1")
            .contains("+ github.com/acme/api (worked in)")
    );
    fs::remove_dir_all(&api).unwrap();
    let told = home.prompt("s1");
    assert!(
        told.contains("Projects changed: - github.com/acme/api (no longer worked in)"),
        "{told}"
    );
}

/// Whether `session`'s next prompt joined each of `keys`, as worked in.
fn joined(told: &str, keys: &[&str]) -> bool {
    keys.iter()
        .all(|key| told.contains(&format!("+ github.com/acme/{key} (worked in)")))
}

// S1, S2, S3 and S5: a command works where its `git -C`, its `cd` (until
// its subshell ends) and its paths take it.
#[test]
fn a_command_works_where_its_git_c_cd_and_paths_take_it() {
    for (line, keys) in [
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
        let told = home.prompt("s1");
        assert!(joined(&told, keys), "{line}: {told}");
        assert_eq!(
            told.matches("(worked in)").count(),
            keys.len(),
            "{line}: {told}"
        );
    }
}

// S10: a session in one repository joins another it works in, beside its
// own; S13: quoted text names no folder.
#[test]
fn a_session_in_a_repository_joins_another_beside_it_and_quoted_text_joins_none() {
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
    assert!(!home.prompt_in(&api, "s1").contains("Projects changed"));
    home.run("s1", &api, "git -C ../web diff");
    let told = home.prompt_in(&api, "s1");
    assert_eq!(
        told.lines()
            .find(|line| line.starts_with("Projects changed")),
        Some("Projects changed: + github.com/acme/web (worked in)"),
        "{told}"
    );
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
