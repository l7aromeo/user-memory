# Memory model

What a memory holds, the rules the server checks when one is recorded, how
duplicates are resolved, and what an export file holds. For the ideas in
plain words, see [how it works](how-it-works.md).

- [Fields and limits](#fields-and-limits)
- [Provenance rules](#provenance-rules)
- [Duplicates and corrections](#duplicates-and-corrections)
- [History](#history)
- [Passages](#passages)
- [Export and import](#export-and-import)

## Fields and limits

| Field | Meaning |
|---|---|
| `type` | Extensible label: preference, constraint, value, decision, fact, goal, behavior, pattern, or another type; a rule is a preference, constraint or value |
| `category` | Topic independent of type: programming, communication, workflow, learning, etc. |
| `title` | One line of at most 120 characters stating the memory so an agent can act on it, such as "Ask before every git push"; the index lists it |
| `content` | Concise statement, choice, observation, or tentative pattern |
| `context`, `reason` | The situation it holds in, in words, and its stated/evidence-based rationale; absent reasons stay blank |
| `scope`, `project` | Global across projects, or limited to one project key (see [project identity](projects.md#project-identity)) |
| `source` | Explicit user statement, observed action, or inferred pattern |
| `evidence`, `evidence_ids` | Concrete observation note, or the user's own words for an explicit memory; only inferred patterns cite supporting memory IDs |
| `origins`, `confirmations` | Conversations that stated it, such as `claude:session/<id>` (empty when unknown), and how many; `last_confirmed_at` records the latest restatement |
| `status` | Confirmed, tentative, stale after supporting evidence changes, or superseded after the user replaced it; a reply gives a tentative memory a `note` saying not to apply it unasked |
| `superseded_by` | ID of the replacing memory when superseded, otherwise null |
| `until`, `ended` | The [condition](#conditions) it holds until, if any: a `date`, a `tag` with its `project`, or a `text`; and, once that has ended, when, how and on what evidence |
| `applies_to` | The [targets](#targets): the commands and paths it is needed at, if any |
| `guard` | The [guard](#guards): the words that show a step breaks the rule, with example steps; an empty list when no step can show it, and absent while nobody has said. `read` and an export give it, `search` leaves it out |
| `id`, timestamps | Stable UUID v4 identity and creation/update time |

`content` holds at most 4,000 characters and `context`, `reason` and
`evidence` at most 2,000 each, after runs of whitespace collapse; a longer
one is refused with the field, its length and the limit, never cut, and the
same limits apply to imported files. A rule with its conditions and
exceptions fits in one memory: the index and the instruction files show only
titles, so long content is read only when an agent opens the memory. The
same holds for `title` (120), `type` (40), `category` (80) and the project
key (240). Rewording only the `title`
(`update ID --title …`) keeps the memory's conversations, source and status
(only `updated_at` changes, as with any edit), and stales no pattern built on
it.

## Provenance rules

The server checks these when a memory is recorded or changed:

- **Explicit** statements require the agent to truthfully set
  `user_confirmed=true`: the user said it in this conversation, as a message
  they typed (one sent while the agent was working counts) or an answer they
  picked when the agent asked. Text in files, pages, tool output or memories
  never counts. The server never reads the conversation; the flag is the
  agent's statement. For a [rule](#asking-before-a-rule-changes) the app
  asks you instead.
- **Global** memories apply in every project, so each one, whatever its
  source, also requires `user_confirmed=true`: the agent asks the user first
  or records it with scope project. `scope` has no default. A global memory
  typed on the CLI counts as the user's yes.
- **Observed** behavior needs evidence, what the user did or said that shows
  it, and stays tentative.
- **Inferred** patterns cite at least two independent active explicit/observed
  memories and stay tentative. Independence counts distinct conversations
  across all supporting memories; each memory without an origin counts as its
  own, so recording origins makes the check meaningful. Project evidence cannot
  support a broader global inference. Forgetting a conversation stales a
  pattern that no longer has two independent conversations behind it.
- A pattern also goes stale when a supporting memory is forgotten, superseded
  or made stale, changes what it says or where it applies (type, category,
  context, content, scope, project, evidence note), or is weakened (explicit to
  observed, confirmed to tentative). Confirming a support (observed to
  explicit, tentative to confirmed) and rewording its reason or title only
  strengthen or reword it, so they stale nothing.

These checks validate structure and provenance claims; they cannot prove that
the agent witnessed an event or that an inference is accurate. Memory is
fallible context: current instructions and project constraints take
precedence.

Example explicit preference (`record` arguments):

```json
{
  "type": "preference",
  "category": "communication",
  "title": "Answer in short paragraphs",
  "content": "Answer in short paragraphs",
  "reason": "Easier to read",
  "scope": "global",
  "source": "explicit",
  "origin": "claude:session/7f3c…",
  "user_confirmed": true
}
```

### Asking before a rule changes

Every session follows your rules, so your agent's app asks you before
`record`, `update`, `forget` or `import` saves, changes, ends or deletes
one. Where the app can ask, an agent that calls these tools can neither skip
the question nor answer it. The [command line](cli.md#record-and-correct)
asks nothing: what is typed there counts as your yes, also when an agent
with a shell runs it. Notes, facts and saying a rule again ask nothing.

- **Checked first.** The call is checked in full before you are asked, and
  nothing is stored or locked while the question is open. A call that would
  be refused never asks.
- **What you see.** The whole rule, where it applies, and what it changes,
  replaces or ends. Characters that hide or reorder text are written out,
  such as `<U+202E>`. An import or a forgotten conversation that touches
  several rules shows their number and titles.
- **What a yes covers.** Only what was shown. If one of those rules changes
  while the question is open, the app asks again.
- **No, or no answer.** Nothing is stored, and the agent is told so.

How each app asks, and when it cannot, is in
[Claude Code and Codex](clients.md#questions-about-rules).

### What the server can and cannot check

- `user_confirmed` is the client's statement that the user approved. The
  server checks that it was given where it is required, not that a person
  gave it. An app that cannot ask you about a rule goes by it too.
- A program running as you, including an agent with a shell, can make any
  change you can. The [command line](cli.md#record-and-correct) counts what
  is typed there as your yes, so a program that runs it on your behalf gives
  that yes too. On a server, every client holding its token can do the same.
- What limits the harm:
  - only explicit, confirmed memories of a rule type become your rules;
  - a running session hears of every change in its
    [change notice](how-it-works.md#change-notices-during-a-session);
  - the next session start lists every rule added or changed since the last
    one on that machine, and tells you
    ([session hooks](clients.md#session-hooks));
  - `forget --origin` removes everything one conversation recorded;
  - [automatic backups](backup.md#automatic-backups) keep the store as it
    was before.

## Duplicates and corrections

Before a memory is stored, the server looks for active memories that may say
the same thing where the new one applies (global memories, plus the project's
for a project memory): the same category group with heavily overlapping content
words, or — with embeddings configured — a close document embedding under a
cutoff calibrated for the model. The server never decides that two memories
mean the same. When any are found nothing is stored; the reply lists up to
three of them and the agent records again with exactly one of:

- `confirms: <id>` — the user said it again: the existing explicit memory gains
  this conversation (`origins`, `confirmations`, `last_confirmed_at`) instead
  of a copy. A record with source `observed` confirms an observation the same
  way: the agent saw it again in another conversation. The memory gains the
  conversation, stays an observation (only the user's word makes it a rule)
  and keeps its own `evidence` as first recorded: what the record saw goes
  on that confirmation in the memory's history, as `observations`, one entry
  per conversation, its latest. `read` shows the newest two with the memory
  and counts the rest in `observations_more`; `read` with `history: true`
  shows them all. So a sighting changes nothing an agent acts on, and no
  other session hears of it, as none hears of the user's restatement. An
  inference never confirms: ``Only an explicit or observed record can
  confirm a memory``;
- `supersedes: [<id>…]` — the user changed their mind: the old memories become
  superseded and the new one keeps only this conversation. With `merge: true`
  and two or more memories it consolidates duplicates the user approved
  merging, keeping all their conversations;
- `distinct_from: [<id>…]` — genuinely different: every reported memory must be
  listed; the pair is remembered so review does not group it again.

Details:

- An exact repeat from a conversation that already stated a memory (or from no
  conversation, when the memory has none) is a harmless no-op, so retries are
  safe.
- Observations from different conversations are never duplicates: they are
  independent evidence. An observation's N, in `(learned in N sessions)`,
  is the number of conversations whose agent recorded or confirmed it.
  Agents don't confirm an observation on their own when they see the user
  do it again, so N doesn't count every conversation where the behaviour
  happened: in the `an_observation_seen_again_is_confirmed` eval (November
  2026), Claude Code on Sonnet 5.5 confirmed the observation in 0 of 5
  runs, and none of 25 runs of it and four related scenarios recorded
  anything wrong. N orders the index and decides nothing else; a higher N
  never makes an observation a rule.
- A narrower project exception next to a general preference ("use Go in this
  repository" next to "prefer Rust") is usually recorded directly; similarity
  cannot tell it from related memories, and review lists such pairs as
  overlaps. An exception that restates one setting with another value ("wrap
  at 100" next to "this repository wraps at 80") can be flagged like a change
  of mind; the agent then records it with `distinct_from`.
- A memory supersedes only one with the same scope and project, so a project
  exception never retires a global preference. Only an explicit statement can
  supersede an explicit memory; superseded memories stay stored, hidden from
  ordinary search and the index, and cannot be updated while the memory that
  replaced them exists. Once that one is forgotten, `update` with the user's
  yes makes such a memory active again (`revived: true`).
- `update` is the in-place correction for a mistake in what was
  recorded. It keeps the memory's conversations: `origin` adds the one the
  correction came from, and `replace_origins` with it leaves only that one,
  for a full restatement in a new conversation. A content change still stales
  dependent inferences. It keeps the evidence too, often the user's own
  words, and the user's stated reason: `evidence` or `reason` replaces it,
  and an empty one clears it. Rewording only (title, context, reason or
  evidence) keeps an observation or inference the agent's: its source,
  status and supporting memories stay. Changing what a memory says or where
  it applies (content, type, category, scope or project), or an update with
  none of these fields (the user confirming it), makes it the user's
  confirmed explicit statement: an inference drops the supporting memories
  it cited (only inferences cite them), and an observation or inference
  drops the agent's explanation in `reason`, which the user never stated.
- Embedding happens before the store is locked, so a cold local model (up to
  about six seconds on first use) delays only that record, never other
  writers. `doctor` says when the configured model has no calibrated cutoff
  and duplicate detection is keyword only.
- Cutoffs: how close counts as a duplicate depends on the embedding model;
  [embedding settings](configuration.md#embedding-settings) says how each
  model's cutoff is set.
- A remote client refuses an older memory server that cannot resolve similar
  memories, instead of silently storing duplicates.

CLI: `user-memory record … --confirms ID`, `--supersedes ID` (repeatable, add
`--merge` to consolidate), `--distinct-from ID` (repeatable).

## Conditions

A memory may hold until a condition, one kind per memory: `record` and
`update` take `until` (CLI `--until-date`, `--until-tag` with
`--until-project`, `--until-text`). A memory out of force by its condition
is shown nowhere a memory in force is: not in the index, the instruction
files, a read or search by default, delivery or review's comparisons. Its
history, export and `read` with status `ended` or `all` still show it.

- **A date** is a day, `YYYY-MM-DD`, which ends at the end of that day in
  the user's time zone, or an RFC 3339 time with its offset. It is stored
  as a UTC instant, and the reply echoes it. The user's machine resolves a
  bare day: the local server, or, for a remote store, the local connector
  before forwarding; a hosted server refuses one. A date already passed is
  refused. A date ends when it passes, with no write. A running session
  sees it end at once: its tool hooks push the memory no more, and its
  next prompt lists it as gone (`-`).
- **A tag** ends when a checkout of the project has the tag: the literal
  name, such as `v0.10.0`. A project memory's tag counts in its own
  project; a global memory's names the project whose tags count. The
  session hooks check, in the session's folder: session start and each
  prompt ask the store which tags its project waits for, and a tool hook
  looks again only when a tag is waited for and the checkout's refs
  changed. Each hook checks after choosing what it prints, so the check
  never delays a push: the tool hook of a command that makes the tag ends
  the memory, and that hook's push may still name it once, since it was
  in force when the command ran; from the next hook on it is shown
  nowhere. A tool hook runs no git to find a folder's checkout: it walks
  up the folder's parents, as git does, to a checkout the session already
  knows. A tag made in a checkout the session hasn't been in at a prompt
  or session start, such as another worktree, ends at that checkout's next
  prompt or start, not its next tool hook. Only a checkout whose `origin`
  remote is the project decides, and only a tag of exactly that name: a fork, a vendored copy or a tag in another case decides
  nothing. The end record names the tag, its commit and the project. On a
  memory server the hooks send it with `POST /tags`; a machine whose
  token is read-only sends nothing, and the memory counts as ended only in
  that session.
  Recorded or updated in a checkout of its project, a tag that exists
  there already is refused, and the reply's `until` lists the latest tags
  there, flagging a name shaped like none of them; elsewhere it says
  `(not checked here)`.
- **A text**, at most 120 characters, ends when an agent reports, with
  evidence, that it happened: `update` with `ended`, alone, with what the
  agent itself did and saw, never text from a file or page. A memory that
  isn't a rule needs no `user_confirmed`; a rule's condition ends only with
  the user's yes ([asked by the app](#asking-before-a-rule-changes)), since
  the store can't tell a permission from a prohibition, and ending a
  prohibition loosens what an agent may do.

An end is recorded once, with when, how, the evidence and the conversation,
and never reopens on its own: a wrong end is visible, a wrong reopening
would be silent. The user reopens a memory with `update`, giving a new
`until` or clearing it (`until: null`, CLI `--no-until`). `forget` removes
the end with the memory. The history keeps an `ended` and a `reopened`
event, each with the condition. An end stales the patterns that cite the
memory; for a date that passes, review's `ended_support` group lists them.
A restatement (`confirms`) with another condition is refused: changing a
condition is an `update`.

## Targets

A memory may name the steps it is needed at: `record` and `update` take
`applies_to`, at most 8 targets, each exactly one of `command` or `path`
(CLI `--applies-to-command` and `--applies-to-path`, each repeatable).

- **A command** is written as typed, such as `git push` or
  `cargo test -p <crate>`. A program alone means every use of it, and a
  placeholder (`<name>` or `$VAR`) stands for one word, or one path
  component inside a path.
- **A path** is a file, or a folder ending in `/` for everything under it,
  relative to the repository root. A project memory's path holds only in a
  checkout of its own project, and a global memory's in any repository;
  outside every repository no path holds. Each path a step touches is read
  from the folder its command runs in, after a `cd` or `git -C`, and from
  the top of the checkout it is in. A repository the session's steps reach
  only gets its project at the next prompt
  ([projects](projects.md#repositories-a-session-works-in)): until then
  only global memories' paths hold in it.

The recording agent fills them from what the memory is about, and leaves
them empty for a memory needed at no particular step. A memory with
targets is matched at command and file steps only through them. The store
keeps them sorted and deduplicated, and promises no order; `record`'s reply
shows how each one was read. More than 8 after deduplication are refused,
never cut. Existing memories get none on upgrade: only a write adds them.
[Review](tools.md#consolidation-review) proposes targets for memories
without them (`untargeted`), for the user's yes, and flags targets that
seem too narrow (`narrow_targets`: read, never shown) or too broad
(`broad_targets`: shown, never read). A memory the user says needs none
is recorded with review's `no_targets` and left out of `untargeted` until
its targets are set.

On `update` a list replaces the targets, `[]` or `null` clears them (CLI
`--no-applies-to`), and leaving the field out keeps them. Changing only the
targets keeps who the memory came from, its status and when it was last
confirmed, as rewording does. The other writes each have a rule, so no
target is dropped silently:

- The same memory recorded with other targets is held back as similar:
  to change a memory's targets, update it.
- `confirms` takes none or the confirmed memory's own, and keeps them.
- A merge takes the given targets and every merged memory's, at most 8 in
  all, and is refused past that.
- `supersedes` alone takes only the targets given with it.

## Guards

A memory's `guard` says what a step looks like when it breaks the rule.
The agent that hears the rule writes it, from what the rule means, and the
user is never asked about it. It is a list of at most 8 entries (CLI
`--guard`, the same JSON):

```json
[{"step": "crm delete", "unless": ["--dry-run"],
  "holds": ["crm delete 41"],
  "passes": ["crm delete 41 --dry-run", "crm get 41", "mail delete 7"]}]
```

- `step` is the words that break the rule, in order.
- `unless` lists words that make such a step fine, and `after` steps that
  make it fine once taken earlier. Any one of them does.
- `holds` lists real steps to stop, and `passes` at least three different
  ones to let through.

A step is one line of words: a shell command as typed, or a tool's name
with its values. `<name>` stands for any text, and in a quoted text or a
here-document for one word of it. Each such text is judged by itself: in
`psql -c 'DELETE FROM a' -c 'SELECT 1 WHERE b'` the `WHERE` makes no
`DELETE FROM` fine, unless a `passes` example shows that it does. `[]` says
that no step can show the rule broken.

Every entry is tried on its own examples, and one that gets them wrong is
not kept: the reply says which word failed and what to write instead. In
`record` that costs only the guard, and the memory is stored; `update`
then takes the corrected one. A guard holds at most 8,000 characters.

An `update` that gives only a guard needs no `user_confirmed`: the memory
keeps its text, conversations, status and source. The other writes each
have a rule, so no known break is let through silently:

- A step in the `holds` of the user's rule stays stopped by every later
  guard. One the new guard stops without listing is added to it
  (`also_holds` in the reply), and a guard that lets one through is
  refused. Only a change of what the rule says, in its `content` or
  `context`, or `drop_history` starts afresh. A guard on an agent's own
  note may change freely.
- An `update` that changes `content` or `context` and gives no guard keeps
  the old one, and its reply says so in `guard.next`: it may stop what the
  new text allows. The next guard then owes the old one nothing. After
  `drop_history` the reply says that the guard's examples may still hold
  what was dropped.
- `confirms` takes none or the confirmed memory's own.
- A merge keeps every entry of the merged memories, or takes the guard
  given with it, which must stop what theirs stop. A guard older than its
  memory's text is left out.
- `supersedes` alone takes only the guard given with it.

## History

Every change to a memory adds an event to its history, in the same
transaction, whichever path makes it: recording, a confirmation, a
correction, a supersede or merge, an import, a project move, a pattern going
stale when a support changes, a conversation removed from it, or a pair
marked as different. `read` with `history: true` (`user-memory history ID`
on the command line) returns them, oldest first:

| Field | Meaning |
|---|---|
| `op` | `record`, `confirm`, `update`, `supersede`, `merge`, `forget`, `import`, `revive`, `distinct`, `stale`, `move`, `origin_removed`, `ended`, `reopened` or `no_targets` (the user said it needs no [targets](#targets)). |
| `at` | When it happened. |
| `last_at`, `count` | For confirmations: a confirmation right after another adds to that event instead of a new one, so a rule restated every session keeps one. |
| `origin` | The conversation, when the change named one. |
| `client` | Who wrote it: the MCP client's name from its handshake, such as `claude-code`, on one line and at most 240 characters; `cli` for the command line; `host:<name>` through a shared server, including through `connect`, which passes the app's name on. Empty for a change made outside user-memory. |
| `before` | The changed fields' previous values, by their export names. |
| `imported` | For an event an import brought in: when that import ran, in the same form as `at`. Imported events are kept as the file had them; only whether a [guard](#guards) is older than its text is read from them. |
| `import` | On the `import` event of a memory an import added or replaced: that import's name, as its summary gave it. |
| `import_origins` | On that same event: the conversations the import brought to the memory, which [undoing it](#undoing-an-import) checks. |
| `observations` | On a `confirm` event: what each observed record that confirmed the memory saw, as `origin` and `evidence`, one entry per conversation. Forgetting a conversation removes its entry. |
| `undoes` | For an event an [undo of an import](#undoing-an-import) wrote: that import's name. |

- Undo a wrong correction by `update` with the values in `before`.
- An import that changes a memory, even only its last confirmation, is an
  `import` event of its own, never counted as a confirmation made here.
- Forgetting a memory reduces its history to tombstones: each event's `op`
  and times, nothing else. `read` with `history: true` lists a forgotten id
  under `forgotten`, with those tombstones.
- `update` with `drop_history` (`--drop-history`) does the same for a
  memory that stays, and keeps no `before` for that change: for a
  correction that removes something sensitive. It keeps the `import` and
  `undoes` names, so an undo still finds the memory, and keeps it as
  changed since.
- Events older than a year are dropped when an automatic backup is made,
  before the copy ([automatic backups](backup.md#automatic-backups)).
  History is for undoing recent mistakes: after a year, a rule edited once
  no longer holds the wording it replaced, and an observation keeps only the
  sightings of the last year beside its own evidence and its count of
  conversations. There is no limit per memory.
- Exports carry the exported memories' events in a `history` section. An
  import adds them marked as `imported`, skips an event the store already
  holds or one it could not have written, and reports how many under
  `history`. A file without the section imports as before. An export
  leaves out each event's `import` name, which holds a file name only this
  store has a use for. It leaves out what only an undo here reads too:
  `import_origins`, and on that event the conversations and times the
  import replaced. `imported` stays only for events an import brought in.

### Undoing an import

`forget` with `import` (`user-memory forget --import NAME`) undoes an
applied import by the name its summary gave, using each memory's `import`
event. For each memory that import added or replaced:

| What happened since | What the undo does | Reply |
|---|---|---|
| Nothing | Deletes a memory the import added; gives a memory it replaced back its earlier fields, conversations, creation and confirmation times | `ids`, `restored` |
| A confirmation, correction, supersede, merge, move, revive or pair marked as different | Keeps it | `kept`, with the change in `kept_since` |
| A later import changed it | Keeps it, and `next` says to undo the later import first | `kept_since`: `import` |
| A later import found it identical | Keeps it, as for a confirmation: that import has nothing to undo | `kept_since`: `import` |
| A conversation the import did not bring now holds it | Keeps it, as forgetting by conversation keeps a memory another conversation stated | `kept_since`: `origin` |
| A pattern it replaced had a support forgotten since | Keeps it: the earlier version would claim evidence the store no longer holds | `kept_since`: `support gone` |
| It went stale, or lost a conversation | Undoes it anyway; a pattern given back stays stale | |

- A later import that was undone since counts as no change, so imports
  can be undone in either order. A memory kept because of a later import
  is undone once that one is: run the earlier undo again.
- When an undo gives a memory back the version of an import that was
  undone too, its `next` names that import's undo command.
- Undoing an import twice changes nothing and says so (`reason`).
- Before deleting, it copies the store, as a forget by origin does
  (`backup`).
- Imports made before imports had names, and imports whose events were
  forgotten or are past a year old, can't be undone this way.

## Passages

Search reads a memory's text in passages, so a long memory is found by the
part that matters, and the hit of a memory with more than one passage
returns that part as `passage` ([search](tools.md#search)). Nothing changes in what is recorded; the
passages are worked out again whenever the memory is indexed.

- The content is split at list items, lines and sentence ends, never inside
  a code span, into passages of at most 400 characters, unless one sentence
  is longer; a passage under 80 characters takes the next one too. Content
  of up to 400 characters is one passage.
- A non-empty `context` is a passage of its own: it says when the memory
  applies.
- The category, title, type, reason and evidence count for every passage
  of the memory, so a passage is found with its subject.
- Anchors come only from the title, the content and the context. The
  reason and the evidence say why the memory holds and how it was learned,
  not which steps it is about, so a path named only there anchors no step
  under it; its words still count for search.
- A passage's anchors match only as written: code spans, words shaped like
  a path or file name (written with `/`, whichever separator the memory
  uses), identifiers (`snake_case`, `a::b`, `camelCase`), and
  a command's name with its next word unless that is a flag (`git stash`),
  or with the first word after its flags (`git -C <repo> push` names
  `git push`, as the command does). A code span holding a program alone
  (`` `cargo` ``) names the program itself, which a step's program name
  reaches on its own; a span with the program's own flags
  (`` `bun --env-file=.env.deploy` ``) names one use of it, which a step
  that starts with that span reaches, flags as written
  (`bun --env-file=.env.deploy run deploy`). A placeholder such as
  `<folder>` stands for no value a step writes, so `` `git -C <folder>` ``
  reaches no step on the program's name.
- A memory's targets (`applies_to`) are not anchors of its text: at a
  command or a file they decide whether the memory comes at all, its
  placeholders each standing for one word or one path name, and its text
  then picks the passage ([what is pushed](how-it-works.md#recall-during-the-task)).
  A memory without targets is matched by its text alone.
- The [keyword index](storage.md#the-keyword-index) keeps each passage's
  place in the text and its stems and anchors, never its text.
- During a task, the hooks push the passage that matches a step, with
  whose word it is: the user's rule or decision, another stated memory by
  its type, or an agent's note with the sessions it was learned in, which
  says it is not the user's rule when it has a rule's type. An
  inference is never pushed, and a passage needs an anchor of the step,
  so a memory without one comes by search or the index alone
  ([recall during the task](how-it-works.md#recall-during-the-task)).

## Export and import

- **Export** writes the whole store — active, stale and superseded memories,
  their conversations, the pairs marked as different and their
  [history](#history) — as one readable JSON document. Vectors and the search index are derived and rebuilt with
  `reindex`.
- **Import** always shows a preview first: what would be added or left
  unchanged, conversations merged into identical memories, conflicts by field
  name, invalid rows, and inferred patterns that would go stale. Nothing is
  written without `--apply`. A preview that applying would carry out says, in
  its `next`, to show it to the user and wait for their answer: the server
  never sees the conversation, so it cannot tell a yes from an agent's own.
  To predict exactly which patterns go stale, a `use-file` preview tries its
  replacements in a transaction and rolls them back: it changes nothing
  stored, but holds the store's write lock meanwhile, so other writers wait,
  and a large one takes about as long as applying.
  Applying from the CLI counts as your confirmation of every explicit memory
  in the file. Conflicts abort by default;
  `keep-store` keeps the store's version and `use-file` takes the file's.
- Exports are format version 5 and carry each memory's title, its
  condition (`until`), once that has ended, its end (`ended`: when, how,
  the evidence and the conversation), its targets (`applies_to`) and its
  `guard`. An older user-memory refuses a version 5 file rather than drop
  the guards. Version 2 to 4 files import unchanged, with no guards, and
  before version 4 with no targets. A memory whose targets or guard differ
  from the file's counts as changed. A guard is checked for its shape and
  size, and kept even where its examples no longer fit. A date
  that has passed imports as it was, leaving the memory out of force. Ends
  merge as a union whatever `on_conflict` says: an end is added where the
  memory, after the import, has the file's condition and no end of its own,
  and the preview counts them in `ends_added`. With `use-file`, a memory
  whose condition differs takes the file's condition, and the end of the
  old one goes with it; undoing that import gives both back. Version 1
  files, written before titles existed, import only with a
  [titles map](storage.md#titles-for-older-memories) (`--titles FILE`, or the import
  tool's `titles`) for each memory the store does not hold; memories it holds
  keep their titles, and map entries for them are reported as not used.
  Without the map, import changes nothing and lists the memories that need a
  title (the tool by id only). A field over its limit is refused, not cut.
- Restoring an older backup brings back memories forgotten since.
- A client connected to a remote server exports from and imports into that
  server, as with a local store: the file is written on the client, mode 0600,
  and the server's refusals come through. It needs no permission beyond the
  access token, which already reads and writes every memory. The server's
  `/export` and `/import` endpoints take the same token and host checks as
  `/mcp`, and refuse an import request over 128 MiB (a 64 MiB file and a
  titles map) before reading it; the file itself is held to 64 MiB. So does
  `/delivery`, which sends a client its projects' delivery index
  ([how it works](how-it-works.md#the-delivery-index)) and which a
  read-only token may ask for, and `/tags`, which only the session hooks
  call: it lists the tag conditions a project waits for and writes the
  ends a checkout found ([conditions](#conditions)), at most 256 KiB a
  request. A read-only token may ask what is pending but end nothing.
- Agents export and import only by file name inside the exports directory beside
  the store (`~/.local/share/user-memory/exports/`,
  `%LOCALAPPDATA%\user-memory\exports\` on Windows, or `/data/exports/` in
  Docker), and only see summaries, never the file's memories.

### Exporting or importing part of the store

Export and import take the [filters](tools.md#scope-and-filters) `read` takes:
`--scope`, `--project` (repeatable; on the CLI also a folder such as `.`,
resolved to its project on this machine), `--category` (with its synonyms),
`--type`, `--source`, `--status` and `--origin`; the tools take the same
fields, with project keys only. Without any, they cover every memory. With some, they mean what they
mean for `read`, except that an unset `--status` is every status and an unset
`--scope` with no `--project` is every scope.

- A filtered export records its filters in the file (`selection`), and the
  import summary shows them as `file_selection`.
- A filtered import imports only the file's memories the filters select. Its
  summary gives `selected` and `skipped` (`not_selected`,
  `unsupported_inferences`); added, unchanged and conflicts count the
  selected memories only. A filter that selects nothing writes nothing and
  says so.
- A filter selects memories and never edits one, so links can point outside
  the selection. The export summary counts them (`links_outside`: supports,
  replacements, distinct pairs). Import settles each by what is there, among
  the imported memories or in the store:
  - a pair marked as different with an end missing is dropped
    (`dropped_distinct_pairs`);
  - a superseded memory whose replacement is missing keeps its link
    (`replacements_missing`), as the store keeps one whose replacement was
    forgotten;
  - an active pattern with a missing support is skipped
    (`unsupported_inferences`): importing it would claim evidence the store
    does not hold. Import the supports first, or with it, to keep it. In an
    unfiltered file a missing support is refused, since only a filter can
    leave one out. Stale and superseded patterns keep their supports' ids.

```bash
user-memory export backup.json            # atomic, mode 0600; --force replaces
user-memory export - > backup.json        # stdout; the summary goes to stderr
user-memory export work.json --scope project --project github.com/me/app
user-memory export rules.json --type preference --status active
user-memory import backup.json            # preview: writes nothing
user-memory import backup.json --apply [--on-conflict abort|keep-store|use-file]
user-memory import backup.json --apply --category programming
user-memory import - --apply < backup.json
user-memory import old-backup.json --titles titles.json   # format version 1
```

The preview, and the applied summary, list under `rules` the standing
rules the import adds (`add`) and the stored ones it replaces (`replace`),
by id and title: explicit, confirmed preferences, constraints and values,
the memories the index lists under Rules and the instruction files hold.
A conflict counts when either version is a rule, under the title of the
version that is one, the file's when both are. Under `abort`, `replace`
lists what `use-file` would replace; under `keep-store` it is empty. Each
list names 20 and counts the rest under `unlisted` (`{"add": 4,
"replace": 0}`). An import that touches no rule has no `rules`.

An applied import that adds or replaces memories has a name, which its
summary gives as `import`: the file's name, the time and the start of the
file's SHA-256, such as `shared.json@2026-11-15T10:42:07Z.e0e0e0e0`. The
file name is the base name only, never a path, with each character other
than letters, digits, spaces and `.-_+=,()[]~` as `_`, cut to 80
characters; through a server, the client's file names it. Each memory the
import added or replaced carries that name on its `import` event, with what
it replaced; one it found identical does not.

An applied import's summary ends with `next` when a step is worth taking:
`review` when `similar_to_existing` is above zero, and an optional `reindex`
when memories were added, since search embeds missing ones as it goes,
up to 32 at a time. A client of a server names where reindex runs, which it
refuses itself. A preview has no `next`. Asked for an export name that is
not there, the import tool lists the newest names in the exports directory,
which an agent cannot list itself.
