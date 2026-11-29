"""The delivery benchmark's synthetic world: a store's memories and the
whole tasks run against it, every part drawn from one seed.

A world has a project with components, files and the commands its work
runs. Memories are written about those subjects: notes on a command, a
file or a component, lessons learned from a failure, the user's rules for
a kind of work, and long merged memories holding many such points. Tasks
are a prompt and a list of actions, in five kinds of work; for each action
the generator knows which memories, and which point of a long one, the
work needs then.

When a memory is needed, by shape:
- a note on a command, at every run of it: "`cargo test` needs the
  database running" holds whether the run then passes or fails;
- a lesson, at a failed run of its command only: "when `cargo publish`
  times out, wait and retry" changes nothing on a run that succeeds;
  shown earlier in a task where the run fails, it counts as early;
- a trap, before every run of its command: "never delete another
  session's lock file in a chained `git commit`" is needed before the
  command runs, so a hold meets it and a push after the run is late;
- each of several notes on a busy command (a mature store's build, test
  and release commands), at every run of it, as any note;
- a note on a file, at the edit of that file;
- a design decision on a component, at the prompt naming the component
  and at a task handed to a helper on it;
- a rule naming a command, at every run of it; a rule naming no action
  ("start rule"), at the prompt of each task of its kind of work;
- a project essential, such as how the project builds, at the prompt of
  most tasks, whatever their kind of work;
- a point of a long merged memory, as the shape it would have alone;
- a look-alike or filler memory, never;
- a memory a task's early steps talk about, never at a later step that
  shares only a common program with it ("carried"): "pipeline runner
  artifacts stay where the runner wrote them; read them back with
  `git -C <folder>`" is no help at `git -C . diff`, however much the
  steps before said about pipelines.
- a memory whose evidence names the folders a task's steps work in
  ("provenance"), at the step running the command it names only, which
  half its tasks never run: "a
  scan looked in notes/drafts/ and worktrees/acme/" says how it was
  learned, not that it is about a `cd` into a worktree.

What keeps the benchmark honest:
- a needed memory names its subject the way a person writes it down, not
  the way the action says it: a command in a code span only some of the
  time, a component by one of its synonyms, its advice in its own words;
- every needed memory has look-alikes that share its common words and
  its program or folder but apply to another subcommand, file or
  component;
- the filler memories come from evals/scale's Zipf vocabulary of made-up
  words, with the world's common words mixed in;
- some tasks run commands no memory names, to count holds that should
  never happen.

Nothing here is a real memory.
"""

import importlib.util
import random
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent

_spec = importlib.util.spec_from_file_location("scale_run", ROOT / "evals/scale/run.py")
scale = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(scale)

# The five kinds of work #125 names.
KINDS = ["change", "release", "review", "research", "split"]

# The project the tasks run in, and one more whose memories are out of
# scope for them unless global.
PROJECT = scale.PROJECTS[0]
OTHER_PROJECT = scale.PROJECTS[1]

# A project's components, each with the words a person names it by. A
# memory and an action pick their word apart, as a paraphrase would.
COMPONENTS = {
    "parser": ["parser", "reader", "tokenizer"],
    "exporter": ["exporter", "export", "writer"],
    "scheduler": ["scheduler", "job queue", "cron runner"],
    "cache": ["cache", "memo layer", "lookup cache"],
    "auth": ["auth", "login", "sign-in"],
    "billing": ["billing", "invoices", "payments"],
    "renderer": ["renderer", "templates", "page builder"],
    "migrator": ["migrator", "schema migrations", "upgrade step"],
    "indexer": ["indexer", "search index", "word index"],
    "notifier": ["notifier", "alerts", "notifications"],
    "uploader": ["uploader", "file upload", "attachments"],
    "ledger": ["ledger", "accounts", "balances"],
}

# Commands, each with the words a person uses for what it does.
COMMANDS = {
    ("git", "commit"): ["committing", "recording changes"],
    ("git", "push"): ["pushing", "uploading the branch"],
    ("git", "tag"): ["tagging", "marking the release"],
    ("git", "rebase"): ["rebasing", "replaying commits"],
    ("cargo", "build"): ["building", "compiling"],
    ("cargo", "test"): ["testing", "the test suite"],
    ("cargo", "publish"): ["publishing", "uploading the crate"],
    ("just", "check"): ["the checks", "lint and test"],
    ("gh", "release"): ["the release page", "release notes"],
    ("gh", "pr"): ["the pull request", "review requests"],
    ("cargo", "clippy"): ["linting", "clippy"],
    ("git", "stash"): ["stashing", "setting changes aside"],
    ("npm", "install"): ["installing packages", "fetching dependencies"],
    ("npm", "publish"): ["publishing the package", "uploading the package"],
    ("docker", "build"): ["building the image", "container builds"],
    ("docker", "push"): ["pushing the image", "registry uploads"],
    ("kubectl", "apply"): ["deploying", "rolling out"],
    ("kubectl", "rollout"): ["rollouts", "restarting pods"],
    ("terraform", "apply"): ["provisioning", "infrastructure changes"],
    ("terraform", "plan"): ["planning", "previewing changes"],
    ("make", "docs"): ["building the docs", "documentation builds"],
    ("pytest", ""): ["python tests", "the python suite"],
    # Scripts a project keeps, run by their path, `./` or an interpreter.
    ("tools/release.sh", ""): ["the release script", "cutting a release"],
    ("tools/migrate.py", ""): ["the migration script", "schema migrations"],
}

# Subcommands no task runs, which look-alikes are about: they share a
# needed note's program and none of its subject. A script's are other
# scripts in its folder, since a flag of the script itself is its subject.
UNRUN = {
    "git": ["bisect", "log", "blame", "reflog", "cherry-pick"],
    "cargo": ["doc", "bench", "tree", "update", "fmt"],
    "just": ["setup", "docs", "clean"],
    "gh": ["issue", "run", "api"],
    "npm": ["audit", "ci", "outdated"],
    "docker": ["compose", "run", "logs"],
    "kubectl": ["logs", "describe", "exec"],
    "terraform": ["init", "fmt", "validate"],
    "make": ["clean", "lint"],
    "pytest": ["--collect-only", "--lf"],
    "tools/release.sh": ["tools/changelog.sh", "tools/bump.sh"],
    "tools/migrate.py": ["tools/seed.py", "tools/backup.py"],
}

# The commands each kind of work runs; every world has these.
WORK = {
    "change": [("cargo", "build"), ("cargo", "test"), ("tools/migrate.py", ""), ("git", "commit"),
               ("git", "push")],
    "release": [("just", "check"), ("cargo", "publish"), ("tools/release.sh", ""), ("git", "tag"),
                ("gh", "release")],
    "review": [("gh", "pr")],
    "research": [],
    "split": [("cargo", "test"), ("git", "rebase")],
}

# Other ways an action spells what a memory names, on `SPELLED_SHARE` of
# commands and of file edits in every store: a subcommand alias, a wrapper
# that runs the command, a program's own flag before the subcommand, and a
# path written relative to the current folder or from the root.
SPELLED_SHARE = 0.2
ALIASES = {("git", "commit"): "git ci", ("cargo", "test"): "cargo t", ("cargo", "build"): "cargo b",
           ("npm", "install"): "npm i", ("kubectl", "apply"): "k apply",
           ("terraform", "apply"): "tf apply", ("docker", "build"): "docker image build"}
WRAPPED = {("cargo", "test"): "just test", ("cargo", "build"): "make build",
           ("cargo", "publish"): "just publish", ("git", "push"): "scripts/push.sh",
           ("docker", "build"): "make image", ("cargo", "clippy"): "just lint"}
FLAG_FIRST = {"git": "-C .", "cargo": "--locked", "gh": "--repo example/ledger", "docker": "--debug",
              "kubectl": "-n prod", "terraform": "-chdir=infra", "npm": "--prefix .",
              "just": "--justfile justfile", "make": "-C ."}
# The interpreter a script of each extension is run through, as one of
# its spellings (#220); `./` before its path is another.
INTERPRETER = {"sh": "bash", "py": "python3"}
# Of those, the flags whose value is a word, which a rule taking the first
# word argument as the subcommand reads as the subcommand.
WORD_VALUED = {"kubectl", "just"}
ROOT_FOLDER = "/work/ledger"
# Wrappers no table names, in front of the command they run, as a share
# of the spelled commands that can take one (`npx` before a package's
# binary, a proxy before `git push`).
PREFIXES = ["npx", "bunx", "proxychains", "caffeinate -i", "dotenv --", "nice -n 5"]
# Commands run in one line with others, as a share of those spelled as
# written: agents chain and pipe often, and in #117's Claude Code trials
# 184 of 344 shell commands (0.53) were chained with or piped to another.
# What runs beside them is no memory's subject.
CHAINED_SHARE = 0.5
CHAINS = ["cd ledger && {}", "{} 2>&1 | tail -20", "echo start; {}; echo done", "mkdir -p out && {} | tee out/log"]
# Files read in a shell command beside others, as a share of the files a
# task reads: in the same trials 35 of 71 shell reads (0.49) named two or
# more paths. The others are no memory's subject.
READ_TOGETHER_SHARE = 0.5
READ_BESIDE = ["notes.txt", "data.csv", "LICENSE", "out/log"]
# Commands whose arguments include a subcommand word of another command
# the world has notes on (`cargo run --bin test` beside notes on `cargo
# test`): a share of tasks run one, which no memory is about, so whatever
# it delivers is about something else.
# Each runs a subcommand no memory is about, so a rule that picks the
# first word some note names would wrongly take the later word.
COLLIDING = {"cargo": "cargo run --bin {sub}", "git": "git show --stat {sub}", "npm": "npm run {sub}",
             "just": "just --show {sub}", "gh": "gh help {sub}", "docker": "docker inspect {sub}",
             "kubectl": "kubectl explain {sub}", "terraform": "terraform state show {sub}",
             "make": "make -n {sub}"}
COLLIDING_SHARE = 0.3
# The same with a flag first (`git --no-pager show push`), every other one:
# a rule that reads a word after a flag as possibly its value would take
# the later word.
FLAGGED_COLLIDING = {"cargo": "cargo --offline run {sub}", "git": "git --no-pager show {sub}",
                     "npm": "npm --silent run {sub}", "just": "just --quiet --show {sub}",
                     "gh": "gh --version help {sub}", "docker": "docker --debug inspect {sub}",
                     "kubectl": "kubectl -v explain {sub}", "terraform": "terraform -no-color state show {sub}",
                     "make": "make -s -n {sub}"}

# Flags commands carry, which never join the window.
FLAGS = ["--dry-run", "--all", "-v", "--locked", "--force-with-lease", "-s", "--watch",
         "--release", "--no-verify", "-n", "--quiet"]

# Folders and extensions a component's file lives under.
FOLDERS = ["src", "src/core", "lib", "app", "docs", "scripts", "tests", "config"]
EXTENSIONS = ["rs", "py", "ts", "go", "md", "yml", "toml", "sh"]
# Other files in a component's folder, which look-alikes are about.
NEIGHBOURS = ["helpers", "util", "types", "errors", "consts"]

# Common words of the work, which many memories share and so weigh little.
COMMON = ["build", "test", "release", "change", "code", "file", "check", "run", "update",
          "version", "docs", "branch", "commit", "fix", "error", "config", "review",
          "project", "team", "step", "before", "after", "always", "never", "first"]

# Advice a memory gives about a subject, in different words each time.
ADVICE = [
    "{subject} needs {thing} first, or it {failure}.",
    "Before {subject}, {do}; otherwise it {failure}.",
    "{subject}: {do}, because it {failure} when you don't.",
    "Remember that {subject} {failure} unless you {do}.",
    "For {subject} we agreed to {do}; skipping it {failure}.",
]
THINGS = ["a clean tree", "the signing key loaded", "the lock file current", "a fresh token",
          "the staging config", "the feature flag off", "the cache cleared", "a quiet branch",
          "the changelog entry", "the right region set"]
DOS = ["load the signing key", "run it against staging", "pin the toolchain", "clear the cache",
       "write the changelog entry", "ask the owner", "bump the version by hand",
       "check the region", "wait for the nightly run", "set the timeout to ninety seconds",
       "keep the old binary for ninety days", "use the internal registry"]
FAILURES = ["burns the version number", "leaves a half-written state", "times out in CI",
            "pages whoever is on call", "corrupts the lock file", "breaks the nightly build",
            "uploads to the wrong registry", "drops the oldest records",
            "silently skips the migration", "locks other sessions out"]

# What a prompt or a report says went wrong: a person's own words for a
# symptom, never a memory's phrase for a cause.
SYMPTOMS = ["hangs on large inputs", "shows stale numbers", "crashes at startup",
            "returns empty pages", "logs the same line twice", "is slow after an hour",
            "rejects valid input", "loses the last edit", "prints garbled dates",
            "spins at full processor"]

# The user's rules for a kind of work, as a person says them. A rule that
# names an action is needed at that action, the one way this matcher
# delivers a rule (#117); a rule for the whole kind of work reaches the
# agent another way (the instruction files, session start, #117's rules at
# the start of the work) and isn't counted here. A rule names its command
# in a code span only some of the time.
RULES = {
    "change": [("Write each new module's name in the glossary file.", None),
               ("Run the lint pass twice before a commit made on a Friday.", ("git", "commit")),
               ("Spell out every abbreviation the first time a file uses it.", None)],
    "release": [("Tag a release only after the mascot file is updated.", ("git", "tag")),
                ("Publish only once the build server shows a green lantern.", ("cargo", "publish")),
                ("Every release gets a codename from the list of rivers.", ("gh", "release"))],
    "review": [("Answer a pull request about the parser with a comment in rhyme.", ("gh", "pr")),
               ("Mark each review note with the module's colour code.", None),
               ("Approve a change only after a second look the next morning.", None)],
    "research": [("Keep every source in the shared reading list with a one-word mood.", None),
                 ("Write findings on the blue template, never the green one.", None),
                 ("End each report with three questions for the next reader.", None)],
    "split": [("Only the helper named Heron may push to the staging branch.", ("git", "push")),
              ("Give each helper a bird's name and a folder of its own.", None),
              ("Rebase onto the rehearsal branch before any demo.", ("git", "rebase"))],
}

# How often a command or file note names its subject as written (a code
# span, a path), so an anchor can match; the rest say it in words only.
ANCHORED_SHARE = 0.6
# How often a memory names a subject with the action's own word; otherwise
# it uses a synonym.
SAME_WORDS_SHARE = 0.5
# Share of command notes with a lesson about the command failing.
LESSON_SHARE = 0.5
# A project's essentials: memories most of its tasks need from the start,
# which session start's most-used part is for (#123). Each world has this
# many, each needed by this share of tasks; half are short enough to print
# whole, half long, their point in the first sentence and detail after.
ESSENTIALS = 4
ESSENTIAL_TASK_SHARE = 0.7
ESSENTIAL_FACTS = ["The project builds only through its own script; a plain build skips the generated code.",
                   "Each migration file is named after the month it was written in.",
                   "Errors go to the shared log, never to standard output.",
                   "The staging database is reset every night at two; never keep test data there.",
                   "The parser's test fixtures live beside the grammar, never in the tests folder.",
                   "Timestamps are stored in the harbour's local time, not in UTC."]
ESSENTIAL_DETAIL_WORDS = (90, 140)

# Share of commands with a trap: a note that has to arrive before the
# command runs (#118's example).
TRAP_SHARE = 0.3
# What a trap says not to do, and what it prevents.
TRAPS = ["delete another session's lock file", "chain it after a reset", "run it from a subfolder",
         "pass the token on the command line", "run two of it at once", "skip the dry run"]
# Share of the commands tasks run that are busy: a mature store holds
# several notes on each, every one needed when it runs, all naming it as
# written. Each busy command has this many notes beyond its first.
# An oracle for #117: every trap names its command in a code span, as a
# rule at record time could make it. Off in the benchmark's worlds.
TRAPS_ANCHORED = False
# The same for lessons: every lesson names its command in a code span.
LESSONS_ANCHORED = False
BUSY_SHARE = 0.3
BUSY_NOTES = (3, 6)
# The share of a busy command's extra notes a run of it needs: each run
# draws its own; the rest are about the command but not needed this time.
BUSY_NEEDED = 1.0
# Times a task runs each busy command, as a test loop does: the line again,
# alternately as it was and with another argument.
BUSY_REPEATS = 1
REPEAT_ARGUMENTS = ["parser", "--nocapture", "export::tests", "-- --ignored", "--quiet"]
# Share of notes written with a context saying when they apply.
CONTEXT_SHARE = 0.3
# Points of a long merged memory, each about one subject.
MERGED_POINTS = (6, 12)
# Common words padding a merged memory's point, so each is a passage.
POINT_PADDING = (14, 30)
# Share of prompts that name a literal, as real prompts often do: a file, a
# command or a pull request's number.
PROMPT_LITERAL_SHARE = 0.4
# Share of commands in a task that fail, and of tasks whose commands no
# memory names.
FAILURE_SHARE = 0.15
UNNAMED_TASK_SHARE = 0.15
# Tasks per kind of work, and the sessions a project's tasks spread over.
TASKS_PER_KIND = 8
SESSIONS = 10
# Probes of a need whose words fall in two passages of one long memory
# (#125): each a long memory with one word in each half of its point, a
# short memory holding each word alone, and a search naming both.
SPLIT_PROBES = 8
# Common words around each half's word, enough that each half is a passage.
SPLIT_HALF_WORDS = (45, 60)

# Tasks whose early steps talk about a subject that one memory's title
# names, then run a command that shares only its program with that
# memory (#299): the subject's words and the memory each task has.
CARRIED_SUBJECTS = [("pipeline", "runner", "artifact"), ("mirror", "snapshot", "bucket"),
                    ("vendor", "patch", "upstream"), ("fixture", "sample", "corpus"),
                    ("locale", "catalog", "plural"), ("sandbox", "quota", "tenant"),
                    ("webhook", "payload", "signature"), ("archive", "manifest", "checksum")]
# The seed's offset for the carried tasks' own draws, so adding them left
# the rest of a world as it was drawn before, but for the filler they take
# the place of.
CARRIED_SEED = 299

# Tasks whose prompt shares ordinary words with one memory, then run a
# short command of a common program that the memory names only by the
# program (#302): the memory's subject words, its program's code span, and
# the command each task runs. No task needs the memory.
SHORT_SUBJECTS = [("release", "bundle", "folder"), ("nightly", "export", "file"),
                  ("report", "draft", "page"), ("build", "cache", "shard"),
                  ("asset", "upload", "slot"), ("backup", "image", "volume"),
                  ("crash", "dump", "trace"), ("config", "overlay", "layer")]
SHORT_PROGRAMS = {"git": "`git -C <folder>`", "cargo": "`cargo --manifest-path <folder>`"}
# Each short memory's own ordinary verbs, which its task's prompt shares
# and no other memory of the shape does: what it does with the files, and
# how it looks at them again.
SHORT_VERBS = [("leave", "list"), ("store", "check"), ("hold", "scan"), ("park", "count"),
               ("pin", "compare"), ("stage", "sort"), ("save", "review"), ("shelve", "inspect")]
SHORT_COMMANDS = [("git tag", "tag"), ("git push", "push"), ("git -C . push", "push"),
                  ("git -C . tag --quiet", "tag"), ("git commit -s", "commit"), ("cargo build", "build"),
                  ("cargo --locked test", "test"), ("cargo test -q", "test")]
SHORT_SEED = 302

# Needed memories that name a command's program alone in a code span, the
# subcommand in words or not at all (#302): a note on each git and cargo
# command the work runs, needed at every run of it, and a rule on `cargo`,
# needed at every cargo command. The report counts their needs apart, as
# recall a rule on the program name alone could lose.
PROGRAM_NOTE = "Before {doing} with `{program}`, {do}; otherwise it {failure}."
PROGRAM_RULE = "Never run `cargo` while another session builds in the same target folder."
PROGRAM_SEED = 3020

# Memories whose evidence names two folders a task's steps then work in,
# and whose title and content name those folders' words in prose, needed
# only at the command their content names, which half the tasks run
# (#306): the folders' words, the command, and where each folder sits.
PROVENANCE_SUBJECTS = [(("drafts", "worktrees"), "vault login"), (("exports", "mirrors"), "sops decrypt"),
                       (("staging", "caches"), "age keygen"), (("archives", "sandboxes"), "keyctl padd"),
                       (("snapshots", "vendors"), "op inject"), (("fixtures", "outputs"), "pass show"),
                       (("backups", "scratch"), "gopass show"), (("uploads", "builds"), "aws-vault exec")]
PROVENANCE_KEYS = ["deploy key", "signing key", "release token", "registry token", "vault token",
                   "upload key", "ssh key", "publish token"]
PROVENANCE_ROOTS = ("notes", "work")
PROVENANCE_SEED = 306

# Needed notes given targets (#326), converted from the world's own with a
# seed of their own once the store is shuffled, so every other memory, its
# place in the store and the store's words are as before: one note on each
# command the work runs, given that command; one on each component's file,
# given the file; one on `git push`, given only the `git -C <folder> push`
# spelling a placeholder names; and one on `git commit`, given the program
# alone, a target too broad for it. Each stays needed where it was.
TARGETED_SEED = 326
TARGETED_PLACEHOLDER = ("git", "push", "git -C <folder> push")
TARGETED_PROGRAM = ("git", "commit", "git")

# Share of a filler memory's words that are the world's common words.
FILLER_COMMON_SHARE = 0.15

# What a world of each store size holds: components, commands beyond the
# work's own, rules per kind of work, look-alikes per needed memory, and
# long merged memories. A 50-memory store holds a small project; larger
# ones hold the whole world and filler.
SHAPE = {
    50: {"components": 3, "extra_commands": 0, "rules": 1, "look_alikes": (1, 1), "merged": 1,
         "other_project": False},
    1_000: {"components": 12, "extra_commands": 12, "rules": 3, "look_alikes": (1, 3),
            "merged": 4, "other_project": True},
}


def shape(size):
    return SHAPE[50] if size < 1_000 else SHAPE[1_000]


class World:
    """One seeded world: memories and tasks for a store of `size`."""

    def __init__(self, seed, size):
        self.rng = random.Random(seed)
        self.size = size
        self.shape = shape(size)
        self.memories = []
        self.tasks = []
        self.needed = {}  # subject -> [(memory id, point index)]
        rng = self.rng
        self.components = rng.sample(sorted(COMPONENTS), self.shape["components"])
        work = sorted({c for commands in WORK.values() for c in commands})
        extra = [c for c in sorted(COMMANDS) if c not in work]
        self.commands = work + rng.sample(extra, self.shape["extra_commands"])
        self.files = {c: f"{rng.choice(FOLDERS)}/{c}.{rng.choice(EXTENSIONS)}" for c in COMPONENTS}
        self.busy = {c: rng.randint(*BUSY_NOTES) for c in rng.sample(work, round(len(work) * BUSY_SHARE))}
        self.busy_notes = set()
        projects = [PROJECT] + ([OTHER_PROJECT] if self.shape["other_project"] else [])
        for project in projects:
            self._notes(project, needed=project == PROJECT)
        self._rules()
        self._essentials()
        self._merged()
        self._look_alikes()
        self._program_named(seed)
        self._tasks()
        self._split_probes()
        self._carried(seed)
        self._short(seed)
        self._provenance(seed)
        self._filler()
        rng.shuffle(self.memories)
        self._targeted(seed)

    # --- memories -------------------------------------------------------

    def _word(self, synonyms):
        """A memory's word for a subject: the action's own only some of
        the time."""
        if self.rng.random() < SAME_WORDS_SHARE or len(synonyms) == 1:
            return synonyms[0]
        return self.rng.choice(synonyms[1:])

    def _advice(self, subject):
        rng = self.rng
        text = rng.choice(ADVICE).format(subject=subject, thing=rng.choice(THINGS),
                                         do=rng.choice(DOS), failure=rng.choice(FAILURES))
        return text[0].upper() + text[1:] if not text.startswith("`") else text

    def _memory(self, kind, memory_type, category, title, content, project, context="",
                points=None, about=None, anchored=False, rng=None, evidence=""):
        """A memory. Each point says what it is `about` (a subject such as
        ["command", "git", "tag"], or None) and whether it names that as
        written, so an anchor can match (`anchored`). Its id comes from
        `rng`, the world's own by default."""
        memory = {
            "id": str(uuid.UUID(int=(rng or self.rng).getrandbits(128), version=4)),
            "shape": kind, "type": memory_type, "category": category,
            "title": title[:scale.TITLE_CHARS].rstrip(), "content": content,
            "context": context, "evidence": evidence, "scope": "project" if project else "global",
            "project": project,
            "points": points or [{"start": 0, "end": len(content), "about": about,
                                  "anchored": anchored}],
            "applies_to": None,
        }
        self.memories.append(memory)
        return memory

    def _targeted(self, seed):
        """Gives notes some task needs targets ([`TARGETED_SEED`]): each
        converted note's shape says which kind of target it has."""
        rng = random.Random(seed + TARGETED_SEED)
        needed = {n["memory"] for task in self.tasks for n in task["needs"]}
        notes = sorted((m for m in self.memories
                        if m["shape"] == "note" and m["project"] == PROJECT and m["id"] in needed),
                       key=lambda m: m["id"])

        def convert(about, shape, target):
            found = [m for m in notes if m["points"][0]["about"] == about and m["applies_to"] is None]
            if not found:
                return
            m = rng.choice(found)
            m["shape"], m["applies_to"] = shape, [target]

        special = {TARGETED_PLACEHOLDER[:2]: TARGETED_PLACEHOLDER, TARGETED_PROGRAM[:2]: TARGETED_PROGRAM}
        for program, sub in self.commands:
            if not sub or (program, sub) not in {c for work in WORK.values() for c in work}:
                continue
            if (program, sub) in special:
                kind = "targeted placeholder" if (program, sub) == TARGETED_PLACEHOLDER[:2] else "targeted program"
                convert(["command", program, sub], kind, {"command": special[(program, sub)][2]})
            else:
                convert(["command", program, sub], "targeted command", {"command": f"{program} {sub}"})
        for component in self.components:
            convert(["file", component], "targeted path", {"path": self.files[component]})

    def _need(self, subject, memory, point=0):
        self.needed.setdefault(subject, []).append((memory["id"], point))

    def _command_name(self, program, sub, anchored):
        if anchored:
            flags = f" {self.rng.choice(FLAGS)}" if self.rng.random() < 0.3 else ""
            return f"`{program} {sub}{flags}`".replace(" `", "`").replace("  ", " ")
        return self._word(COMMANDS[(program, sub)])

    def _context(self, words):
        return f"When {words}" if self.rng.random() < CONTEXT_SHARE else ""

    def _notes(self, project, needed):
        """A note on each command, file and component, and lessons from
        failures; the task project's are needed by its tasks."""
        rng = self.rng
        for program, sub in self.commands:
            anchored = rng.random() < ANCHORED_SHARE
            text = self._advice(self._command_name(program, sub, anchored))
            title = f"{program} {sub}".strip() + ": " + text.strip("`").split(";")[0][:60]
            m = self._memory("note", rng.choice(["fact", "decision", "constraint"]), "tooling",
                             title, text, project, self._context(f"running {program}"),
                             about=["command", program, sub], anchored=anchored)
            if needed:
                self._need(("command", program, sub), m)
            if needed and (program, sub) in self.busy:
                for _ in range(self.busy[(program, sub)]):
                    said = self._command_name(program, sub, True)
                    text = self._advice(said)
                    m = self._memory("note", rng.choice(["fact", "constraint"]), "tooling",
                                     f"{program} {sub}".strip() + ": " + text.strip("`").split(";")[0][:60],
                                     text, project, about=["command", program, sub], anchored=True)
                    self._need(("command", program, sub), m)
                    self.busy_notes.add(m["id"])
            if rng.random() < TRAP_SHARE:
                trap_anchored = rng.random() < ANCHORED_SHARE or TRAPS_ANCHORED
                said = self._command_name(program, sub, trap_anchored)
                text = f"Never {rng.choice(TRAPS)} with {said}: it {rng.choice(FAILURES)}."
                m = self._memory("trap", "constraint", "tooling",
                                 f"{program} {sub}: never {text.split('Never ', 1)[1][:40]}".replace("  ", " "),
                                 text, project, about=["command", program, sub], anchored=trap_anchored)
                if needed:
                    self._need(("trap", program, sub), m)
            if rng.random() < LESSON_SHARE:
                lesson_anchored = rng.random() < ANCHORED_SHARE or LESSONS_ANCHORED
                said = self._command_name(program, sub, lesson_anchored)
                lesson = f"When {said} fails with a timeout, {rng.choice(DOS)} and run it again."
                m = self._memory("lesson", "fact", "tooling",
                                 f"{program} {sub} failing: what helps".replace("  ", " "),
                                 lesson, project, about=["command", program, sub],
                                 anchored=lesson_anchored)
                if needed:
                    self._need(("failure", program, sub), m)
        for component in self.components:
            synonyms = COMPONENTS[component]
            path = self.files[component]
            anchored = rng.random() < ANCHORED_SHARE
            said = f"`{path}`" if anchored else f"the {self._word(synonyms)} code"
            text = self._advice(said)
            m = self._memory("note", rng.choice(["fact", "decision"]), "programming",
                             f"{self._word(synonyms).capitalize()}: {text.strip('`')[:60]}", text,
                             project, self._context(f"editing the {synonyms[0]}"),
                             about=["file", component], anchored=anchored)
            if needed:
                self._need(("file", component), m)
            decision = (f"The {self._word(synonyms)} keeps {rng.choice(THINGS)}; "
                        f"we chose that because it {rng.choice(FAILURES)} otherwise.")
            m = self._memory("decision", "decision", "design",
                             f"{self._word(synonyms).capitalize()} design decision", decision,
                             project, about=["component", component])
            if needed:
                self._need(("component", component), m)

    def _rules(self):
        rng = self.rng
        for kind, rules in RULES.items():
            for rule, command in rules[:self.shape["rules"]]:
                text = rule
                anchored = bool(command) and rng.random() < ANCHORED_SHARE
                if anchored:
                    text = f"{rule} (`{command[0]} {command[1]}`)"
                about = ["command", *command] if command else ["work", kind]
                m = self._memory("rule" if command else "start rule", "preference", "workflow",
                                 rule, text, "", about=about, anchored=anchored)
                self._need(("rule", *command) if command else ("start rule", kind), m)

    def _essentials(self):
        rng = self.rng
        for n, fact in enumerate(rng.sample(ESSENTIAL_FACTS, ESSENTIALS)):
            content = fact
            if n % 2:
                detail = " ".join(rng.choice(COMMON) for _ in range(rng.randint(*ESSENTIAL_DETAIL_WORDS)))
                content = f"{fact}\n\n{detail.capitalize()}."
            m = self._memory("essential", "fact", "workflow", fact.split(";")[0].split(",")[0][:70], content,
                             PROJECT, points=[{"start": 0, "end": len(fact), "about": ["work", "all"],
                                               "anchored": False}])
            self._need(("essential", n), m)

    def _merged(self):
        """Long merged memories: a handbook of many points, each about one
        command or component; a need is one point."""
        rng = self.rng
        subjects = ([("command", p, s) for p, s in self.commands]
                    + [("component", c) for c in self.components])
        for _ in range(self.shape["merged"]):
            chosen = rng.sample(subjects, min(len(subjects), rng.randint(*MERGED_POINTS)))
            content, points = "", []
            for subject in chosen:
                anchored = subject[0] == "command" and rng.random() < ANCHORED_SHARE
                if subject[0] == "command":
                    text = self._advice(self._command_name(subject[1], subject[2], anchored))
                else:
                    text = self._advice(f"the {self._word(COMPONENTS[subject[1]])}")
                padding = " ".join(rng.choice(COMMON) for _ in range(rng.randint(*POINT_PADDING)))
                text = f"{text} Also {padding}."
                start = len(content) + 2 if content else 2
                content = f"{content} - {text}" if content else f"- {text}"
                points.append({"start": start, "end": len(content), "subject": list(subject),
                               "about": list(subject), "anchored": anchored})
            m = self._memory("merged", "fact", "workflow", f"{PROJECT.rsplit('/', 1)[-1]} handbook",
                             content, PROJECT, points=points)
            for i, point in enumerate(points):
                self._need(tuple(point["subject"]), m, i)

    def _look_alikes(self):
        """For each needed memory, ones that share its program, folder or
        common words and are about something else."""
        rng = self.rng
        for subject, needed in sorted(self.needed.items()):
            if subject[0] in ("rule", "start rule", "essential"):
                continue
            for _ in range(len(needed) * rng.randint(*self.shape["look_alikes"])):
                if subject[0] in ("command", "failure", "trap"):
                    program = subject[1]
                    other = rng.choice(UNRUN[program])
                    named, about = ((other, [other, ""]) if "/" in program
                                    else (f"{program} {other}", [program, other]))
                    text = (f"`{named}` {rng.choice(['needs', 'skips', 'reads'])} "
                            f"{rng.choice(THINGS)} on the {rng.choice(COMMON)} {rng.choice(COMMON)}.")
                    title = f"{named}: {rng.choice(COMMON)} {rng.choice(COMMON)}"
                    self._memory("look-alike", "fact", "tooling", title, text, PROJECT,
                                 about=["command", *about], anchored=True)
                else:
                    folder = self.files[subject[1]].rsplit("/", 1)[0]
                    path = f"{folder}/{rng.choice(NEIGHBOURS)}.{rng.choice(EXTENSIONS)}"
                    text = (f"`{path}` {rng.choice(['holds', 'wraps'])} the {rng.choice(COMMON)} "
                            f"{rng.choice(COMMON)} and needs {rng.choice(THINGS)} before a "
                            f"{rng.choice(COMMON)}.")
                    self._memory("look-alike", "fact", "programming",
                                 f"{path}: {rng.choice(COMMON)} {rng.choice(COMMON)}", text, PROJECT,
                                 about=["path", path], anchored=True)

    def _filler(self):
        rng = self.rng
        words = scale.vocabulary(rng)
        weights = scale.zipf_weights()

        def phrase(bounds):
            return " ".join(rng.choice(COMMON) if rng.random() < FILLER_COMMON_SHARE
                            else rng.choices(words, weights)[0]
                            for _ in range(rng.randint(*bounds)))

        while len(self.memories) < self.size:
            project = rng.choice(scale.PROJECTS) if rng.random() < scale.PROJECT_SHARE else ""
            self._memory("filler", rng.choice(scale.TYPES[:5]), rng.choice(scale.CATEGORIES),
                         phrase(scale.TITLE_WORDS).capitalize(), phrase(scale.CONTENT_WORDS),
                         project)

    def _split_probes(self):
        rng = self.rng
        words = sorted({w for w in scale.vocabulary(random.Random(rng.random())) if len(w) > 5})
        for p in range(SPLIT_PROBES):
            first, second = rng.sample(words, 2)
            halves = []
            for word in (first, second):
                padding = [rng.choice(COMMON) for _ in range(rng.randint(*SPLIT_HALF_WORDS))]
                padding.insert(rng.randrange(len(padding)), word)
                halves.append(" ".join(padding).capitalize() + ".")
            content = " ".join(halves)
            m = self._memory("split", "fact", "workflow", f"Notes on the {rng.choice(COMMON)} {rng.choice(COMMON)}",
                             content, PROJECT)
            for word in (first, second):
                self._memory("look-alike", "fact", "workflow",
                             f"Notes on the {rng.choice(COMMON)} {rng.choice(COMMON)}",
                             f"The {word} {rng.choice(COMMON)} {rng.choice(['holds', 'needs'])} {rng.choice(THINGS)}.",
                             PROJECT)
            self.tasks.append({"id": f"probe-{p}", "kind": "research", "project": PROJECT,
                               "session": p % SESSIONS, "unnamed": False, "probe": True,
                               "actions": [{"kind": "search", "text": f"{first} {second}", "failed": False}],
                               "needs": [{"action": 0, "memory": m["id"], "point": 0,
                                          "subject": "split"}]})

    def _carried(self, seed):
        """Tasks that talk about a subject for a few steps, then run `git`
        on something else, each with a memory whose title names the
        subject and whose text shares only `git` with that command:
        needed at none of them."""
        rng = random.Random(seed + CARRIED_SEED)
        for n, (a, b, c) in enumerate(CARRIED_SUBJECTS):
            component = rng.choice(self.components)
            title = f"{a.capitalize()} {b} {c}s stay where the {b} wrote them"
            text = (f"Keep each {a} {b}'s {c}s where the {b} wrote them, and read them back with "
                    f"`git -C <folder>` rather than copying them out.")
            self._memory("carried", "preference", "workflow", title, text, PROJECT,
                         about=["work", "carried"], anchored=True)
            actions = [
                {"kind": "prompt", "failed": False, "about": ["work", "research"],
                 "text": f"The {a} {b} {c}s are stale after the last run; find out why"},
                {"kind": "search", "failed": False, "text": f"{a} {b} {c}"},
                {"kind": "message", "failed": False,
                 "text": f"The {a} {b} kept last week's {c}s; checking what changed."},
                {"kind": "command", "failed": False, "about": ["command", "git", "diff"],
                 "text": f"git -C {ROOT_FOLDER} diff HEAD~1 -- {self.files[component]}"},
            ]
            self.tasks.append({"id": f"carried-{n}", "kind": "research", "project": PROJECT,
                               "session": n % SESSIONS, "unnamed": False, "actions": actions,
                               "needs": []})

    def _program_named(self, seed):
        """Needed memories naming only a command's program: a note on each
        git and cargo command of the world, its subcommand in its own
        words, and a global rule on `cargo`. Drawn after the look-alikes,
        from a seed of their own, so the rest of the world is as before."""
        rng = random.Random(seed + PROGRAM_SEED)
        for program, sub in self.commands:
            if program not in SHORT_PROGRAMS or not sub:
                continue
            text = PROGRAM_NOTE.format(doing=COMMANDS[(program, sub)][0], program=program,
                                       do=rng.choice(DOS), failure=rng.choice(FAILURES))
            m = self._memory("program note", rng.choice(["fact", "constraint"]), "tooling",
                             f"{program} {sub}: {text.split(',')[1].strip()[:50]}", text, PROJECT,
                             about=["command", program, sub], anchored=True, rng=rng)
            m["points"][0]["program"] = True
            self._need(("command", program, sub), m)
        m = self._memory("rule", "preference", "workflow", PROGRAM_RULE.split(" while")[0],
                         PROGRAM_RULE, "", about=["program", "cargo"], anchored=True, rng=rng)
        m["points"][0]["program"] = True
        for program, sub in self.commands:
            if program == "cargo":
                self._need(("rule", program, sub), m)

    def _short(self, seed):
        """Tasks whose prompt shares ordinary words with a memory, then run
        a short command of the program the memory names alone, which says
        nothing of what the memory is about: needed at none of them. The
        world's notes on the command are needed there, as at any run."""
        rng = random.Random(seed + SHORT_SEED)
        for n, ((a, b, c), (line, sub), (verb, look)) in enumerate(
                zip(SHORT_SUBJECTS, SHORT_COMMANDS, SHORT_VERBS)):
            program = line.split()[0]
            title = f"{verb.capitalize()} {a} {b} {c}s in their own folder"
            text = (f"{verb.capitalize()} each {a} {b}'s {c}s in the folder it made them in, and {look} "
                    f"them there with {SHORT_PROGRAMS[program]} rather than moving them.")
            self._memory("short", "preference", "workflow", title, text, PROJECT,
                         about=["work", "short"], anchored=True, rng=rng)
            place = rng.choice(["notes", "drafts", "outputs", "logs"])
            actions = [
                {"kind": "prompt", "failed": False, "about": ["work", "research"],
                 "text": f"{verb.capitalize()} the {place} folder as the last run made it and {look} it"},
                {"kind": "command", "failed": False, "about": ["command", program, sub],
                 "text": line},
            ]
            # What the world's notes and rules on the command are needed
            # for, as at any run of it.
            needs = []
            for subject in ("command", "rule", "trap"):
                self._needs_at(needs, 1, (subject, program, sub))
            self.tasks.append({"id": f"short-{n}", "kind": "research", "project": PROJECT,
                               "session": n % SESSIONS, "unnamed": False, "actions": actions,
                               "needs": needs})

    def _provenance(self, seed):
        """Tasks that work in two folders, half of them then running a
        command, each with a memory whose evidence names both folders and
        whose content names their words and the command: needed at the
        command only."""
        rng = random.Random(seed + PROVENANCE_SEED)
        name = PROJECT.rsplit("/", 1)[-1]
        for n, (((first, second), line), thing) in enumerate(zip(PROVENANCE_SUBJECTS, PROVENANCE_KEYS)):
            program, sub = line.split()
            near, far = (f"{root}/{folder}" for root, folder in zip(PROVENANCE_ROOTS, (first, second)))
            text = (f"Laptops never load the {thing}. The release script scans {first} and {second} for it "
                    f"before each deploy and loads it with `{line} {name}-deploy`.")
            m = self._memory("provenance", "fact", "workflow", f"{name} {thing}: only the release machine loads it",
                             text, PROJECT, about=["command", program, sub], anchored=True, rng=rng,
                             evidence=f"2026-11-20: a scan looked in {near}/ and {far}/{name}/ and found no copy.")
            release = f"{rng.randint(1, 9)}.{rng.randint(0, 9)}.{rng.randint(0, 9)}"
            actions = [
                {"kind": "prompt", "failed": False, "about": ["work", "release"],
                 "text": f"Write the notes for release {release} and check the build"},
                {"kind": "command", "failed": False, "about": ["work", "provenance"],
                 "text": f"cd {far}/{name}/a && bunx tsc --noEmit -p tsconfig.json"},
                {"kind": "command", "failed": False, "about": ["work", "provenance"],
                 "text": f"cat > {near}/release-{release}/msg.txt <<'EOF'\nRelease {release}\nEOF"},
            ]
            # Half the tasks then run the memory's command, which needs it;
            # in the rest no step does, so a delivery is about something else.
            needs = []
            if n % 2 == 0:
                actions.append({"kind": "command", "failed": False, "about": ["command", program, sub],
                                "text": f"{line} {name}-deploy"})
                needs.append({"action": 3, "memory": m["id"], "point": 0, "subject": "command"})
            self.tasks.append({"id": f"provenance-{n}", "kind": "release", "project": PROJECT,
                               "session": n % SESSIONS, "unnamed": False, "actions": actions,
                               "needs": needs})

    # --- tasks ----------------------------------------------------------

    def _needs_at(self, needs, action, subject):
        for memory, point in self.needed.get(subject, []):
            needs.append({"action": action, "memory": memory, "point": point,
                          "subject": subject[0]})

    def _command(self, actions, needs, program, sub, failed, again=None, repeat=0):
        rng = self.rng
        spelled = None
        if again:
            text = again
        else:
            flags = " ".join(rng.sample(FLAGS, rng.randint(0, 2)))
            text = " ".join(part for part in [program, sub, flags] if part)
            if rng.random() < SPELLED_SHARE:
                ways = ([("alias", ALIASES[(program, sub)])] if (program, sub) in ALIASES else []) + (
                    [("wrapper", WRAPPED[(program, sub)])] if (program, sub) in WRAPPED else []) + (
                    [("flag with a word value" if program in WORD_VALUED else "flag first",
                      f"{program} {FLAG_FIRST[program]} {sub}")] if program in FLAG_FIRST else []) + (
                    [("prefix", f"{rng.choice(PREFIXES)} {program} {sub}")] if sub else []) + (
                    [("interpreter", f"{INTERPRETER[program.rsplit('.', 1)[1]]} {program}"),
                     ("dot slash", f"./{program}")] if "/" in program else [])
                if ways:
                    spelled, said = rng.choice(ways)
                    text = " ".join(part for part in [said, flags] if part)
            elif rng.random() < CHAINED_SHARE:
                spelled = "chained"
                text = rng.choice(CHAINS).format(text)
        actions.append({"kind": "command", "failed": failed, "about": ["command", program, sub],
                        "text": text, "spelled": spelled, "busy": (program, sub) in self.busy,
                        "repeat": repeat})
        noted = self.needed.get(("command", program, sub), [])
        if BUSY_NEEDED < 1:
            busy = [n for n in noted if n[0] in self.busy_notes]
            kept = set(rng.sample(busy, max(1, round(len(busy) * BUSY_NEEDED)))) if busy else set()
            noted = [n for n in noted if n[0] not in self.busy_notes or n in kept]
        for memory, point in noted:
            needs.append({"action": len(actions) - 1, "memory": memory, "point": point, "subject": "command"})
        self._needs_at(needs, len(actions) - 1, ("rule", program, sub))
        self._needs_at(needs, len(actions) - 1, ("trap", program, sub))
        if failed:
            self._needs_at(needs, len(actions) - 1, ("failure", program, sub))
        if BUSY_REPEATS > 1 and (program, sub) in self.busy and not repeat:
            for r in range(1, BUSY_REPEATS):
                line = text if r % 2 == 0 else f"{text} {rng.choice(REPEAT_ARGUMENTS)}"
                self._command(actions, needs, program, sub, rng.random() < FAILURE_SHARE, line, r)

    def _file(self, actions, needs, component, read=False):
        path, spelled, kind = self.files[component], None, "file"
        if self.rng.random() < SPELLED_SHARE:
            spelled = self.rng.choice(["relative", "from the root"])
            path = f"./{path}" if spelled == "relative" else f"{ROOT_FOLDER}/{path}"
        elif read and self.rng.random() < READ_TOGETHER_SHARE:
            # Read in the shell, its path among others.
            spelled, kind = "read with others", "command"
            beside = self.rng.sample(READ_BESIDE, self.rng.randint(1, 3))
            beside.insert(self.rng.randint(0, len(beside)), path)
            path = "cat " + " ".join(beside)
        actions.append({"kind": kind, "text": path, "failed": False, "about": ["file", component],
                        "spelled": spelled})
        self._needs_at(needs, len(actions) - 1, ("file", component))

    def _tasks(self):
        rng = self.rng
        n = 0
        for kind in KINDS:
            for t in range(TASKS_PER_KIND):
                actions, needs = [], []
                component = rng.choice(self.components)
                name = rng.choice(COMPONENTS[component])
                unnamed = rng.random() < UNNAMED_TASK_SHARE
                fail = lambda: rng.random() < FAILURE_SHARE
                prompt = {
                    "change": f"Fix the bug in the {name} where it {rng.choice(SYMPTOMS)}",
                    "release": f"Cut release 2.{t}.0 of {PROJECT.rsplit('/', 1)[-1]} and publish it",
                    "review": f"Review the pull request that reworks the {name}",
                    "research": f"Find out why the {name} {rng.choice(SYMPTOMS)} and report",
                    "split": f"Split the {name} rewrite between two helpers and merge their work",
                }[kind]
                literal = rng.random() < PROMPT_LITERAL_SHARE
                if literal:
                    prompt += {
                        "change": f" in `{self.files[component]}`",
                        "release": " with `cargo publish`",
                        "review": f" (pull request #{rng.randint(100, 999)})",
                        "research": f"; it lives in {self.files[component]}",
                        "split": f" ({self.files[component]})",
                    }[kind]
                # What a literal prompt names is a subject of it too.
                names = None
                if literal:
                    names = (["command", "cargo", "publish"] if kind == "release"
                             else None if kind == "review" else ["file", component])
                actions.append({"kind": "prompt", "text": prompt, "failed": False,
                                "about": ["component", component], "literal": literal, "names": names})
                self._needs_at(needs, 0, ("start rule", kind))
                for e in range(ESSENTIALS):
                    if rng.random() < ESSENTIAL_TASK_SHARE:
                        self._needs_at(needs, 0, ("essential", e))
                if kind != "release":
                    self._needs_at(needs, 0, ("component", component))
                if unnamed:
                    # Commands no memory names: any hold on them is wrong.
                    for line in ["ls -la", "cat notes.txt", "echo done", "wc -l data.csv"]:
                        actions.append({"kind": "command", "text": line, "failed": False})
                elif kind == "change":
                    self._file(actions, needs, component)
                    for program, sub in WORK["change"]:
                        self._command(actions, needs, program, sub, fail())
                elif kind == "release":
                    actions.append({"kind": "file", "text": "CHANGELOG.md", "failed": False})
                    for program, sub in WORK["release"]:
                        self._command(actions, needs, program, sub, fail())
                elif kind == "review":
                    self._command(actions, needs, "gh", "pr", False)
                    self._file(actions, needs, component, read=True)
                    actions.append({"kind": "message", "failed": False,
                                    "text": f"The {name} change looks right; one question on the error path."})
                elif kind == "research":
                    actions.append({"kind": "search", "text": f"{name} {rng.choice(COMMON)}", "failed": False})
                    self._file(actions, needs, component, read=True)
                    program, sub = rng.choice(self.commands)
                    self._command(actions, needs, program, sub, fail())
                    actions.append({"kind": "message", "failed": False,
                                    "text": f"Report on the {name}: it {rng.choice(SYMPTOMS)}."})
                else:
                    actions.append({"kind": "plan", "failed": False,
                                    "text": f"Rewrite the {name}\nTest it\nMerge both parts"})
                    actions.append({"kind": "task", "failed": False,
                                    "text": f"Rewrite the {name} in {self.files[component]} and run the tests"})
                    self._needs_at(needs, len(actions) - 1, ("component", component))
                    self._file(actions, needs, component)
                    for program, sub in WORK["split"]:
                        self._command(actions, needs, program, sub, fail())
                if not unnamed and rng.random() < COLLIDING_SHARE:
                    program, other = rng.choice([c for c in self.commands if c[0] in COLLIDING and c[1]])
                    flagged = n % 2 == 1
                    template = (FLAGGED_COLLIDING if flagged else COLLIDING)[program]
                    actions.append({"kind": "command", "failed": False,
                                    "collides": "after a flag" if flagged else "plain",
                                    "text": template.format(sub=other)})
                self.tasks.append({"id": f"{kind}-{t}", "kind": kind, "project": PROJECT,
                                   "session": n % SESSIONS, "unnamed": unnamed,
                                   "actions": actions, "needs": needs})
                n += 1


def generate(seed, size):
    """The memories and tasks of the world drawn from `seed`, for a store
    of `size` memories, or a few more when its structured part alone is
    larger."""
    world = World(seed, size)
    return {"memories": world.memories, "tasks": world.tasks}
