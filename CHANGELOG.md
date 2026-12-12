# Changelog

What changed in each release, newest first.

## v0.10.5

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 18) and exports stay format
  version 4, so nothing is migrated, and 0.10.4 can still open the store.
- No restart: the hook configuration is unchanged, so setup ends with
  ``Setup complete. Open sessions move to this version on their next memory call.``
  and Codex needs no new approval.
- The fix is in the session hooks on each machine, so upgrade the
  machines your agents run on. A memory server needs no change for it.

### Fixed

- **A memory the agent just read is not shown to it again.** After an
  agent read a memory in full with `read`, the next step that matched it
  could still hold a command back to show that memory, or push it after
  the step: the same text twice, and for a hold, a round trip. A memory
  the agent read now counts as shown whole to that agent, as a rule
  session start prints in full does, until the next compaction or 100
  steps on. A subagent's read counts for that subagent only. A memory
  another conversation changes after the read is still listed with `~` at
  the next prompt.

## v0.10.4

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 18) and exports stay format
  version 4, so nothing is migrated, and 0.10.3 can still open the store.
- No restart: the session hooks are unchanged, so setup ends with
  ``Setup complete. Open sessions move to this version on their next memory call.``
  and Codex needs no new approval. New sessions get the updated
  instructions.
- A memory server and its clients work together on 0.10.3 and 0.10.4 in
  any pairing.
- A session open across the upgrade that had loaded another repository
  because one of its steps worked there drops that repository at its next
  prompt, with the line
  `Projects changed: - github.com/acme/api (worked in; link it to keep it)`.
  Until that prompt, the turn already running can still hold a command for
  that repository's memories.

### Fixed

- **A session loads only the projects it is keyed to.** Since 0.10.2, one
  step in another repository, such as a `cd`, a path named in a command or
  a file read, loaded that repository's memories for the rest of the
  session, so a memory about one repository's build could hold a command
  run in another. A session now loads its folder's project, the folders its
  `.user-memory` lists and the repositories the agent links. An agent doing
  real work in another repository links it and unlinks it when the work
  moves on, as the server instructions and the `link` tool now say. A
  memory's `path` targets still match relative to the top of the
  repository a path is in. The `worked in:` group at session start and its
  notices are gone.

## v0.10.3

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 18) and exports stay format
  version 4, so nothing is migrated, and 0.10.2 can still open the store.
- No restart: the session hooks and the MCP tools are unchanged, so setup
  ends with
  ``Setup complete. Open sessions move to this version on their next memory call.``
  and Codex needs no new approval.
- A memory server and its clients work together on 0.10.2 and 0.10.3 in
  any pairing. The fixes for `update`, `forget` and the keyword index
  check take effect where the store is, so on a memory server, upgrade
  the server.
- A store that 0.10.2 reported as damaged for the reason below is sound.
  It needs no repair and no restore: `user-memory doctor` passes once
  0.10.3 opens it.

### Fixed

- **`update` and `forget` work on the installer's Docker server again.**
  Since 0.10.0 they failed with `Read-only file system (os error 30)`
  when they changed or removed a memory's text, and the memory stayed as
  it was. A server installed another way, and a store on your own
  machine, were not affected.
- **doctor no longer reports a sound keyword index as damaged.** On a
  store upgraded to 0.10.2, on your own machine or a memory server's, any
  memory that names a word both in plain words and as code, such as a
  program's name, counted as damaged. `user-memory doctor` failed with
  `search index: the stored words of N memories differ from their text`,
  and `repair` could not clear it. `project move` refused the store for
  the same reason, and the check before the next migration would have
  too.
- **An upgrade no longer tells open sessions that every memory changed.**
  After an upgrade to 0.10.2, the next prompt in a session open across it
  listed every memory as changed, and the agent read each one again. Now
  a session open across an upgrade that changes what counts as a change
  to a memory compares only titles and statuses at its next prompt, so a
  change to a memory's text alone in that interval is not told. The
  upgrade to 0.10.3 gives no such notice, from 0.10.1 or 0.10.2. With a
  memory server, this needs the server on 0.10.3 too.
- **On Windows, a memory server's client no longer misses a step's
  memories** when another program, such as a virus scanner, opens the
  connector's marker file as a hook reads it. The hook waits up to 20 ms
  for the file, as it already did for the delivery files.

## v0.10.2

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- **The store's format changes, from schema version 15 to 18.** Setup
  first backs the store up beside it, as `<store>.v15-<UTC time>.bak`,
  then migrates it in one run. No memory is lost. On a store of 10,000
  memories with 50,000 history events the whole upgrade took 1.1 s, and
  1.7 s with 2,560-dimension vectors (165 MB); the store did not grow.
  The steps: a write that would replace a memory's row is refused (16),
  a memory's targets (17), and the memories review is told need no
  targets, with their history event (18).
- A 0.10.1 binary refuses the new store, so upgrade every machine that
  opens the same store file. To go back to 0.10.1, restore the
  `.v15-<time>.bak` backup and reinstall 0.10.1, as
  [roll back an upgrade](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#roll-back-an-upgrade)
  describes. Memories recorded since the upgrade are lost unless you
  export them first.
- **Upgrade a memory server and its clients together.** The delivery index
  changes format, so a client gets no pushes or holds from its server's
  memories until both run 0.10.2. Each store's keyword index and each
  machine's delivery indexes rebuild on their own, once.
- A memory server behind a reverse proxy: allow `POST /stopped` beside
  `/use`, as the updated example does
  ([memory server](https://github.com/l7aromeo/user-memory/blob/main/docs/server.md)).
  Until the proxy lets it through, an agent's note keeps holding a command
  back however often agents run past it.
- `record` and `update` take `applies_to`, and `review` takes
  `no_targets`, only from a memory server that runs 0.10.2 or later. An
  older server refuses them, and the agent is told nothing was stored or
  changed. Clearing targets (`[]` or `null`) still goes through.
- **Exports are format version 4,** which adds each memory's targets and
  the memories that need none. An older user-memory refuses them; version
  1 to 3 files import unchanged.
- No restart: the session hooks are unchanged, so setup ends with
  ``Setup complete. Open sessions move to this version on their next memory call.``
  and Codex needs no new approval. The `record`, `update` and `review`
  tools gain inputs: Claude Code reloads them during the session, and
  Codex shows them in its next session.
- Existing memories get no targets on upgrade. Ask "review my memories"
  to have the agent propose some.

### New

- **Memories can name the steps they are needed at.** `record` and
  `update` take `applies_to`: up to 8 targets, each a command as typed
  (`git push`, `cargo test -p <crate>`) or a path relative to the
  repository root (a folder ends in `/`). On the command line,
  `--applies-to-command` and `--applies-to-path`, each repeatable, and
  `--no-applies-to` on `update`. A memory with targets is pushed at
  command and file steps only through them; a memory without targets
  comes up on its words, as before. A command target holds that command
  back once, and a path target matches only in a repository: a project
  memory's in its own, a global one's in any. Changing only a memory's
  targets keeps who it came from. Agents are asked to fill them when
  they record
  ([targets](https://github.com/l7aromeo/user-memory/blob/main/docs/memory-model.md#targets)).
- **Review proposes targets and checks them.** `untargeted` lists memories
  without targets, rules first, for the agent to propose some and update
  them with your yes. `narrow_targets` flags targets read in 3 or more
  sessions and never shown, and `broad_targets` targets shown or held in
  10 or more sessions and never read. `review` takes `no_targets`
  (`--no-targets ID`) for memories you say need none, so `untargeted`
  stops listing them.
- **A session follows the repositories its steps work in.** A step such
  as `git -C ../api diff` or a read of a file in another checkout brings
  that repository's project into the session from the next prompt on, up
  to 8, and the notice marks it `(worked in)`
  ([projects](https://github.com/l7aromeo/user-memory/blob/main/docs/projects.md#repositories-a-session-works-in)).
- **A memory server's clients hold a command back,** once, with the
  memory's title, as local clients do, and the outcome reaches the server.

### Changed

- Fewer memories are pushed or held on a command's program name alone: a
  memory that shares only `git` with `git tag` no longer comes after it,
  and one that names `git tag` does.
- A path or code span named only in a memory's reason or evidence no
  longer brings the memory up at a step on that path. Its title, content
  and context still do, and search still finds it by those words.
- Agents may end a memory whose condition their work met without being
  asked, with the command and its output as evidence: an agent's note at
  once, your rule after asking you once.

### Fixed

- A memory that writes a path with `\`, such as `.\scripts\deploy.sh`, is
  now pushed after a step on that path, on every platform.
- A shell test that compares a string with a path no longer pushes
  memories about that path; one that checks a file still does.
- A memory server's refusals, such as a request over its size limit or a
  read-only token's write, reach the client as the refusal, never as a
  connection reset. A client told its session's use is too large stops
  sending those rows again.
- Another program that writes over an existing memory's id or rowid, such
  as with `INSERT OR REPLACE`, is refused with a message naming UPDATE and
  changes nothing. It used to delete the memory it replaced.
- On a slow machine, a subagent's start in Claude Code or Codex now gets
  the memories its task matches, and the rules it printed in full are no
  longer pushed to the subagent again at its next step. Both steps had a
  tool hook's 100 ms; they now have what is left of the start's 5 s.

## v0.10.1

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 15) and exports stay format
  version 3, so nothing is migrated, and 0.10.0 can still open the store.
- No restart: the session hooks and the MCP tools are unchanged, so setup
  ends with
  ``Setup complete. Open sessions move to this version on their next memory call.``
  and Codex needs no new approval.
- Upgrade a memory server and its clients together. A push names a server
  memory's title only when both run 0.10.1; until then pushes there name
  ids alone, as in 0.10.0.
- A memory server behind a reverse proxy: allow `POST /titles` beside
  `/delivery`, as the updated example does
  ([memory server](https://github.com/l7aromeo/user-memory/blob/main/docs/server.md)).
  Until the proxy lets it through, pushes name ids alone, and
  `user-memory doctor` on a client says so.
- On a memory server's client, the connector writes two new files in the
  state folder's `servers/`: a lock, and a file naming its loopback port,
  key and process id. Neither holds a memory or a title
  ([privacy](https://github.com/l7aromeo/user-memory/blob/main/docs/privacy.md)).

### Changed

- **Shorter push lines.** Your own memories carry no label: "The user's
  rule:" and the other labels are gone. An agent's note starts with
  `An agent's note: `, and a note of a rule's type (a preference,
  constraint or value) with `An agent's note, not the user's rule: `, so
  an agent never takes it for your rule. The same holds for a hold of
  several passages, the working set after a compaction, and session
  start's most-used list.
- **A line that asks for a read says "if it applies, read it first"**, in
  place of "read it before applying it", so an agent reads only the
  memories that apply to its step.
- **On a memory server, a push names each memory's title,** instead of its
  id alone, and marks an agent's note as a local push does. The running
  connector keeps the titles in memory, never on disk, and answers the
  hooks on 127.0.0.1, each request and answer sealed with a key only your
  account can read. A hook that gets no title within 25 ms names the id
  alone.

### Fixed

- A push that names a memory by its id alone, as on a memory server or
  when a hook runs out of time, comes once for the memory in 100 steps,
  not again for each of its passages a step matches.
- A here-document's body (`cat > msg.txt <<'EOF'` up to `EOF`) no longer
  pushes memories about the commands or files its text names. A body that
  a shell runs as its script (`bash <<'EOF'`) still does.
- After a command, the steps before it no longer push or hold back a
  memory that the command shares only a common program with, such as
  `git`. They still strengthen a memory the command itself names.
- A file a shell command writes or reads through a redirection
  (`> out.txt`, `>> run.log`, `2> err.log`, `< in.json`), or that `tee`
  writes, now brings the memories about that file whatever the program,
  as the write and read tools do. It used to count for some programs and
  not at all for others. `2>&1` and `/dev/null` name no file.

## v0.10.0

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- **The store's format changes, from schema version 6 to 15.** The
  installer's setup first backs the store up beside it, as
  `<store>.v6-<UTC time>.bak`, then migrates it in one run. No memory is
  lost. On a store of 100,000 memories with vectors (1.3 GB) the whole
  upgrade took 13 to 16 s, and the store grew by 4%. The steps, each in
  this release: history (7), a keyword index that removes a deleted
  memory's words at once (8), passage search (9), the change queue (10),
  keyword-index triggers under any conflict clause (11), session use (12),
  conditions (13), the order of session use's writes (14), and review's
  similar vector pairs (15), whose tables stay empty until the first
  review.
- A 0.9 binary refuses the new store, so upgrade every machine that opens
  it, the server's included. To go back to 0.9.3, restore the
  `.v6-<time>.bak` backup and reinstall 0.9.3, as
  [roll back an upgrade](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#roll-back-an-upgrade)
  describes. Memories recorded since the upgrade are lost unless you
  export them first.
- The installer's Docker server upgrades as before: it builds the new
  image, checks the store, stops the server, backs the store up and
  migrates it inside the volume, then starts the server again. Running the
  installer also updates `compose.yaml` to check the server's health
  without the shared token, which `host token retire-shared` needs. A
  server run from a checkout's `compose.yaml` refuses the old store until
  `docker compose run --rm memory migrate` migrates it.
- **Exports are format version 3.** An older user-memory refuses them;
  version 2 files import unchanged.
- **Setup writes more session hooks:** SubagentStart, PreToolUse,
  PostToolUse, a second SessionStart handler on compact, and Claude Code's
  PreCompact. The installer runs setup; if you installed another way, run
  `user-memory setup` once. In Codex, approve the new hooks once. Codex
  0.145.0 or later also gets the prompt hook's `--context-limit`.
- **Restart Claude Code and Codex once after this upgrade,** as setup
  says: a session 0.9.3 started keeps that binary until its client
  restarts, and the restart also loads the new hooks. From 0.10.0 on, open
  sessions move to a newer binary at their next memory call, with no
  restart.
- A memory server behind a reverse proxy: allow `POST /delivery` beside
  `/export` and `/import`
  ([memory server](https://github.com/l7aromeo/user-memory/blob/main/docs/server.md)).
  Forward `/use`, `/tags`, `/auth/token` and `/` as well, as the updated
  example does; otherwise the session hooks can't send what a session used
  or the tag conditions a checkout ended.
- Each session keeps a `.recall` file beside its snapshot in the state
  folder. A session that is already open moves its file to the newest
  layout in place at its next hook, keeping what it was shown.
- The first session after the upgrade lists no rules as new.
- A client and its memory server tell each other their minimum version:
  session start says when either is below the other's. A memory server
  older than its client refuses `forget` by import and a memory's history,
  and says to upgrade it.

### New

- **Agents get the part of a memory that matches what they do.** Each step
  an agent takes (a command, a file it reads or edits, a failure) is
  matched against your memories, and the passage that matches comes after
  the step, with whose word it is. It works from a local store and from a
  memory server's while its connector runs. Each machine keeps a delivery
  index of its store for this, in the state folder's `delivery/`, and a
  server's clients keep the server's.
- **A command one of your memories names is held back once, before it
  runs,** with the passage as the reason the agent sees. Running the same
  command again runs it. Holds come from this machine's store only. On a
  slow or busy machine the hold still comes, and a rule recorded in
  another terminal holds the agent's very next command. A note matches a
  script however it runs (`./path`, `bash path`) and a program with or
  without `.exe`. An agent's note that agents ran past, unchanged, in
  three sessions in a row no longer holds; it is shown after the command
  instead, and the user's rules always hold. `review` lists such notes as
  a group of kind `stopped`; confirm one to make it hold again.
- **A memory can hold until a date, a release tag or an event:** `record`
  and `update` take `until` (`--until-date`, `--until-tag` with
  `--until-project`, `--until-text`), and `update --ended` reports that an
  event happened. A memory whose condition ended leaves the index, the
  instruction files, search, read and delivery; `review` lists them.
- **Every memory keeps a history of its changes,** with the client that
  made each and the values it replaced: `user-memory history ID`, and
  `read` with `history`. `update --drop-history` removes it; it is dropped
  after a year; exports carry it.
- **Search returns the part of a memory that matched** (`passage`), and
  ranks a long memory by its best part.
- **The index lists first what the project's recent sessions used,** and
  session start shows the project's most-used knowledge after its rules.
- **After a compaction, the agent gets back the memories it worked with,**
  as they are in the store now; in Claude Code the compaction's summary is
  asked to keep their ids and titles.
- **Project rules in every context:** session start shows them first,
  subagents get them when they start, and after a compaction they come
  back.
- **Session start lists the rules added or changed since this machine's
  last session,** and how to remove one that isn't yours; `review` opens
  with the rules and agents' memories of the last 30 days.
- **Each machine can have its own server token,** revocable, read-only or
  with an end date: `user-memory host token add NAME --out FILE`, `list`,
  `revoke` and `retire-shared`. A token unused for 90 days stops working.
  A refused machine says why.
- **`user-memory upgrade`** moves this machine to a newer release the way
  it was installed.
- **`user-memory forget --import NAME`** undoes an applied import. A
  forget by conversation copies the store into the backups folder first.
- **An agent can confirm an observation** in another conversation, and the
  index marks it "(learned in N sessions)": N counts the conversations
  whose agent recorded or confirmed it, and only orders the index.
  "(tentative)" now marks only inferences.
- MCP hosts see each tool's hints: which tools only read, and which change
  or remove memories. `embedding show` and doctor name an embeddings
  endpoint off this machine and count the store's vectors.

### Changed

- An agent's observation reads as an agent's note, never as your rule, in
  `read`, `search`, `review` and a refused `record`'s similar list (a new
  `note` field).
- Agents get clearer guidance on what to record and when, and a next step
  when memory is unavailable; `import`, `forget` and `export` replies gain
  `reason` or `next`.
- The MCP tools' field descriptions are shorter: every session sends about
  2 KB less to the model.
- The change notice's header is reworded, `-` lines carry the memory's
  title, and a session is no longer told of a change only it made.
- The bundled SQLite is 3.54.1.

### Faster

- Forgetting or correcting a memory no longer rewrites the whole search
  index: on 100,000 memories, about 100 ms.
- The session hooks stay within their time limits on a large store.
- Each prompt, session start and listed folder runs one git call fewer.
- Review finds the pairs to compare without comparing every pair: about
  0.2 s by words and 1.5 s with vectors at 10,000 memories, where it took
  one and three minutes.
- Review with an embedding model keeps the similar pairs it finds, so
  later reviews compare only the memories embedded since; the first review
  after the upgrade compares every pair, as before. On a store of more
  than about 70,000 memories through a memory server, run
  `user-memory review` once on the server's machine after upgrading.

### Fixed

- A session that starts while its memory server is down, or refuses the
  token, has its memory tools and recovers when the server is back.
- On Windows, `user-memory upgrade` and setup wait for a binary another
  program holds for a moment.
- A memory server's client answers a tool call the server took but never
  answered, after 150 seconds, and reconnects.
- A server tool call waits 90 seconds at most in all; a backup of a store
  another program keeps locked is tried again later instead of hanging.
- A memory server keeps an agent's session open while a call runs, so a
  call longer than 5 minutes gets its answer.
- A CLI command through a memory server waits up to 150 s for the server's
  answer, as the connector does, instead of 10 s. A write that still gets
  no answer says it may have completed and to search before repeating it.
- Connectors on one machine ask a slow memory server one poll at a time,
  over one MCP session.
- A refused token's 401 is read even when the request was sent in more
  than one write.
- `review` never groups an inferred pattern with its own evidence. Thanks
  to @rafaliazz for the fix
  ([#161](https://github.com/l7aromeo/user-memory/pull/161)).
- Search orders equal matches by whether their negations agree with the
  query's.
- A migration, repair or project move run twice in one second names its
  backup apart (`-2.bak`).
- The Docker server's upgrade says why its store check failed.
- Hosts that ask for resources, prompts or completions get "Method not
  found".

## v0.9.3

### Upgrade

Run the installer again on each machine:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 6), so nothing is migrated,
  and 0.9.2 can still open it.
- Codex's hooks are unchanged, so Codex needs no new approval.
- Then restart your agents and start new sessions: a session that is
  already open keeps the connector it started with.

### Fixed

- **A memory server that stops no longer hangs the session.** On a client
  of a memory server, a call made while the server is down, or with a
  token it refuses, now gets an error instead of hanging, and the session
  keeps its memory: the next call reconnects. A refused token names its
  file. [Troubleshooting](https://github.com/l7aromeo/user-memory/blob/main/docs/troubleshooting.md)
  explains both messages. Thanks to @mikemikimike for the fix
  ([#102](https://github.com/l7aromeo/user-memory/pull/102)).

### Docs

- The server and upgrade docs say that open sessions keep their memory
  while the server restarts: a call during the restart gets an error, and
  the next one reconnects.

## v0.9.2

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 6), so nothing is migrated,
  and 0.9.1 can still open it.
- **Setup now rewrites the store once it has backed it up.** It does this
  each time it runs on a store with memories. The installer's Docker server
  gets the same through its upgrade. The first rewrite after upgrading
  removes text forgotten with earlier versions, which stayed in the store
  file's free space, and the file may shrink.
  - On a store of 100,000 memories the rewrite takes about a third of a
    second.
  - If another program holds the store for more than 30 seconds, setup
    skips the rewrite with a note, and the next setup tries again.
  - Backups made before the upgrade still hold that text. To remove every
    copy, see
    [forget](https://github.com/l7aromeo/user-memory/blob/main/docs/cli.md#forget).
- A server run from a checkout's `compose.yaml` gets the rewrite with
  `docker compose run --rm memory migrate`.
- Codex's hooks are unchanged, so Codex needs no new approval.

### Fixed

- **Forgotten text no longer stays in the store's files.** This covers a
  forget, a correction, and an import that replaces memories. Each now
  removes the old text from the store file, its log and its search index,
  so a backup made afterwards doesn't hold it. Forget and update take about
  0.1 s longer on a store of 100,000 memories.
- **Automatic backups now copy changes followed by a quiet stretch.** The
  server an agent session runs, and the Docker server, back up changes
  once the store has had no change for an hour, and as they stop. That
  backup replaces the day's backup. A store that hasn't changed since its
  newest backup gets no further copy.
- On Windows, a backup failed when a program was reading the day's backup
  as the server replaced it, such as `user-memory backup list` or a virus
  scanner. The server then skipped its backups for an hour, including the
  one as the session ended. It now waits up to two seconds for the reader.
  After any failed backup, the backup as a session ends still runs.
- On the machine that runs the installer's Docker server,
  `user-memory embedding show` and `user-memory embedding sync` now work
  instead of sending you into the container: `show` prints the setting and
  the container's probe, and `sync` runs in the container. Run inside the
  container, `user-memory embedding set` and `user-memory embedding off`
  fail at once, without probing the endpoint first, and say to run them on
  the container's machine.
- When the embeddings endpoint answers with an error, the error now ends
  with the endpoint's own reason, such as a model it doesn't have, a wrong
  API key or a broken Ollama install. Before, it gave only the HTTP status.
  The reason is cut to 300 characters, and the API key is masked if the
  endpoint repeats it.
- An uninstall that removes the store no longer leaves a `backups` folder
  behind when a backup runs at the same moment.

### Docs

- **What forgetting leaves.** The privacy notes list what still holds a
  forgotten memory: older backups, upgrade and repair backups, exports,
  session files and an embeddings endpoint. The forget docs say how to
  remove every copy.
- **Protecting the store and its copies.** The privacy and backup docs say
  how to protect the store if a disk is lost (full-disk encryption), and
  how to protect exports and backups that leave the machine.
- **What `user_confirmed` proves.** The memory model says what the server
  can and cannot check: it checks that `user_confirmed` is given where it
  is required, not that a person gave it.
- The Docker server docs' note on reaching Ollama from Linux now names
  Docker Engine.

## v0.9.1

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format (schema version 6), so nothing is migrated
  and nothing needs your input.
- The installer's Docker server is rebuilt with the new release, as for
  every upgrade.
- Codex's hooks are unchanged, so Codex needs no new approval.

### Fixed

- rustls 0.23.46 fixes an advisory that let a network attacker make later
  TLS connections from user-memory, to the embeddings endpoint, a remote
  memory server or doctor's release check, use only classical key
  exchange, without post-quantum protection
  ([GHSA-w44r-93j7-qv28](https://github.com/advisories/GHSA-w44r-93j7-qv28)).
  The same release fixes three more advisories that don't affect
  user-memory, which never formats a TLS session and uses neither Brotli
  certificate decompression nor ECH (GHSA-c8m5-c952-6cm4,
  GHSA-h2v8-394m-p7vv, GHSA-vp88-798v-h67f).

## v0.9.0

### Upgrade

Run the installer again on each machine, and on the machine that runs your
server:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- **The store's format changes, from schema version 5 to 6.** 0.9 replaces
  an unused copy of every memory's text with a keyword index of each
  memory's stems. The installer first backs the store up beside it, as
  `<store>.v5-<UTC time>.bak`, then migrates it in one transaction. No
  memory, conversation or vector changes. A store of 20,000 memories took
  under a second, and one of 100,000 from 5 to 16 seconds.
- The installer's Docker server upgrades as it did for 0.8: the installer
  builds the new image, checks the store, stops the server, backs the
  store up and migrates it inside the volume, then starts the server again.
- A 0.8 binary refuses a version 6 store, so upgrade every machine that
  opens it, the server's included. To go back to 0.8, restore the
  `.v5-<time>.bak` backup and reinstall 0.8.1, as
  [roll back an upgrade](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#roll-back-an-upgrade)
  describes. Memories recorded since the upgrade are lost unless you export
  them first.
- A server run from a checkout's `compose.yaml` refuses the old store until
  it is migrated there, with `docker compose run --rm memory migrate`
  ([development](https://github.com/l7aromeo/user-memory/blob/main/docs/dev/development.md#a-server-built-from-the-checkout)).
- Codex's hooks are unchanged, so Codex needs no new approval.
- Restart Claude Code and Codex, and start new sessions. A session that was
  already running shows no change notice at its first prompt after the
  upgrade: snapshots from earlier versions are no longer read, so it takes
  a new one.

### New

- **Search ranks your project's memories by relevance.** A project memory
  still wins over a global memory that matches as well, but no longer over
  one that clearly matches better. Without a topic, project memories still
  come first. With semantic search on, search lists only the memories near
  the best match, instead of always the 20 nearest.
- **Keyword search understands word forms.** "releases" finds "release",
  rare words count for more than common ones, and a memory's title counts
  too. A topic word that names a category matches that category ("tool"
  finds tools). On the retrieval benchmark (`just retrieval-bench`), the
  mean reciprocal rank rose from 0.548 to 0.720 with keywords only, and
  from 0.413 to 0.865 with semantic search.
- **Search stays fast as the store grows.** The keyword index finds
  matches without reading every memory: on 100,000 memories a keyword
  search takes about 30 ms, where it took 720 ms. A server keeps each
  memory's current vector in memory, about 10 KB per memory at
  `qwen3-embedding:4b`'s full length, and compares the question with all
  of them at once.

### Fixed

- A rules write could replace an `AGENTS.md` you were saving at that
  moment, and lose part or all of your text. It now waits until the file
  has been unchanged for a second, and leaves a file that keeps changing
  for the next sync. To keep its own back-to-back writes from waiting,
  user-memory records each instruction file it wrote (its path, time, size
  and a hash of its text, never the text) in
  `~/.local/state/user-memory/instructions/`; uninstall removes the records.
- A server stopped answering while its writes waited for another process's
  turn on the store. It now keeps answering, reads included. A write queued
  behind a stalled one fails after 30 seconds with
  ``database is locked: another write in this process kept its write turn on the store for 30 s``
  instead of waiting without limit.
- A long-running server's memory grew with each search. On 100,000
  memories it now stays near 35 MB, where it climbed to 350 MB on macOS.
- A session could get wrong change notices after a build or setup used
  another store, or after a move to a server. Each session's snapshot now
  belongs to the store or server it came from.

## v0.8.1

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format, so nothing is migrated and nothing needs your
  input.
- Codex's hooks are unchanged, so Codex needs no new approval.
- On Windows, a Docker install that stopped with
  ``… is already in use; stop what listens there, or pass --port``
  on a port nothing listens on works now: run the installer again.

### Fixed

- Windows: `install.ps1 -Local docker` no longer refuses every port as
  already in use. On Windows a free port refuses a connection only after
  about two seconds, which the installer's port check took for a listener.
  It now tries to take the port first, and counts it as in use only when
  that fails because the port is taken, or when something answers on it
  ([#1](https://github.com/l7aromeo/user-memory/issues/1)).

## v0.8.0

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
```

- The store keeps its format, so nothing is migrated and nothing needs your
  input.
- Restart Claude Code and Codex, and start new sessions, so agents load the
  updated tools.
- Codex's hooks are unchanged, so Codex needs no new approval.
- `update` keeps a memory's stated reason through a correction, as it keeps
  the evidence; give `reason` to replace it, or an empty one to clear it.
  Before, a content fix erased it. Anything that relied on a content update
  clearing the reason now passes an empty `reason`.
- Rewording an observation or a pattern (its title, context, reason or
  evidence) keeps its source and status: it no longer becomes something
  you stated. Changing its content, type, category, scope or project, or
  confirming it, still makes it yours.
- Scripts that read the JSON of `read` and `search`: a memory's empty
  fields are now left out. Empty texts (`reason`, `context`, `evidence`,
  `project` of a global memory), empty lists (`origins`, `evidence_ids`)
  and nulls (`last_confirmed_at`, `superseded_by`) no longer appear; a
  missing field is empty. Exports keep every field.
- `search` returns 20 matches a page by default, instead of 100, with
  `next_cursor` for the rest; `page_size` (`--page-size`) asks for up to
  200. `index` and `read` by category keep pages of 100.
- A tool call that fails now reaches the agent's client marked as an
  error (`isError`), with the same text. The CLI's memory commands, run
  against a server, exit with a failing status and the server's reason,
  instead of printing its error JSON and exiting 0.
- A server run from a checkout of the repository with its `compose.yaml`
  (not the installer's server), started before 0.7.0: Compose now warns on
  every `up` that its volume was created for another project. That is
  harmless: the volume keeps its memories and is used as it is.
  [Development](https://github.com/l7aromeo/user-memory/blob/main/docs/dev/development.md#a-server-built-from-the-checkout)
  says how to move such a server to the pinned name.

### New

- **Short ids everywhere.** `update`, `forget` and `record`'s `confirms`,
  `supersedes`, `distinct_from` and `evidence_ids` accept the 8-character
  id the index shows, as `read` does.
- **Forget says what it touched.** `forget` reports `staled` (patterns that
  went stale) and `left_superseded` (memories the forgotten one had
  replaced); `update` brings such a memory back, with your yes
  (`revived`).
- **Review that remembers your choice.** Review lists each member's title,
  and `keep` (CLI `--keep ID`, repeatable) leaves a group you choose as it
  is, so review stops proposing it. Review also takes `--projects` on the
  command line.
- **Quieter prompts across a workspace.** The prompt hook keeps every
  project a session has seen as the agent moves between folders, so
  working across a workspace and its repositories no longer fills each
  prompt with notices. A memory whose project leaves is marked `<` with
  "(project no longer loaded)", not as no longer active.
- **Gentler tool calls.** `search` takes `query` for `topic`, and the tools
  take `limit` for `page_size`. Search results say whether they searched
  by meaning (`semantic`). The CLI takes `--projects` for `--project` on
  `index`, `read` and `search`. `link` without an `origin` says where to
  find it, and `index` says "Memory unavailable" only when the store
  fails.
- **Smaller tool schemas.** Fields only user-memory's own client uses are
  no longer in the tools agents load; they are still accepted.
- **Export or import one checkout's memories by folder.** On the command
  line, `user-memory export` and `import` take `--project .` (or another
  folder) as `read` does, naming that checkout's project.
- **Import says what to do next, when there is something.** After an
  applied import, the summary's `next` suggests review when imported
  memories resemble stored ones, and an optional reindex when memories were
  added; on a client of a server it names where reindex runs. A preview no
  longer has one.
- **A missing export lists the ones there are.** Asked for an export name
  that is not in the exports directory, the import tool lists the newest
  names there, so an agent can ask which one the user means.

### Fixed

- `record`'s refusal of a title that is too long says how many characters
  to remove.
- The session start's hint to link another repository says "unless the
  Projects line already lists it", so agents stop linking projects the
  session already loads.
- `user-memory doctor` run inside the installer's Docker server, as the
  docs say, checks the server's store again, instead of stopping because
  nothing is installed in the container.
- `user-memory doctor` shows each embedding setting on one line, also when
  it came through Docker.
- The third-party notices list the dependencies only the Windows builds
  use. v0.7.0's `THIRD_PARTY_NOTICES.txt` has been replaced with the
  complete one.
- The export tool's description says it takes `read`'s filters, so an agent
  asked for part of the memories does not export them all.

## v0.7.0

### Upgrade

Before you upgrade from 0.6.x, keep an export of your memories:

```bash
user-memory export memories-before-0.7.0.json
```

Releases before 0.7.0 can no longer be downloaded, so after the upgrade
0.6.x cannot be reinstalled; the export keeps your memories in a form any
later version imports. In 0.6.x, export runs where the store lives: for the
installer's Docker server, on its machine, through Docker, as
[back up and restore](https://github.com/l7aromeo/user-memory/blob/main/docs/server.md#back-up-and-restore)
shows. Then run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

- The store keeps its format, so nothing is migrated and nothing needs your
  input.
- Restart Claude Code and Codex, and start new sessions.
- Codex's hooks are unchanged on macOS and Linux, so Codex needs no new
  approval.
- A shared server behind a reverse proxy: route `/export` and `/import` to
  the server too, beside `/mcp`, with request bodies up to 129 MiB
  (`client_max_body_size 129m` in nginx). Clients use them for export and
  import (see below). The
  [nginx example](https://github.com/l7aromeo/user-memory/blob/main/docs/server.md#a-shared-server-behind-https)
  has the block to add. Without it, everything else works as before.

### New

- **Windows (preview).** user-memory runs on Windows 10 and 11, x64 and
  ARM64. It is tested in CI on both, but not yet with Claude Code and Codex
  on a real Windows machine; please report what you find in an
  [issue](https://github.com/l7aromeo/user-memory/issues). In PowerShell:

  ```powershell
  irm https://github.com/l7aromeo/user-memory/releases/latest/download/install.ps1 | iex
  ```

  It asks the same questions as on macOS and Linux and takes the same
  options as PowerShell parameters (`-Local docker`, `-NoEmbed`, `-Help`).
  The client goes to `%LOCALAPPDATA%\Programs\user-memory\bin`, which setup
  adds to your user PATH; the store and token live in
  `%LOCALAPPDATA%\user-memory`, readable only by you. The Docker server runs
  in Docker Desktop, and the installer offers Ollama on this PC for semantic
  search. `uninstall.ps1` removes it as `uninstall.sh` does, with the same
  options as parameters. See
  [install on Windows](https://github.com/l7aromeo/user-memory/blob/main/docs/install.md#install-on-windows).
  - The Windows binaries are not code-signed yet. The installer checks each
    download's SHA-256 against the release before it runs it, and says so
    when Smart App Control or an antivirus blocks it; you can check a
    download yourself with `Get-FileHash`.
  - Claude Code's hooks on Windows need Claude Code 2.1.139 or newer: run
    `claude update` first. Setup still writes the hooks for an older one,
    and setup and `user-memory doctor` then ask you to run `claude update`.
  - Codex inside the ChatGPT app is not found on Windows; install the Codex
    CLI.
- **Export and import from any machine.** On a client connected to a memory
  server, `user-memory export FILE` and `user-memory import FILE` now work as
  with a local install: the server sends its memories into a file on your
  machine, or takes your file's. Before, they refused and had to be run where
  the store lives.
- **Export or import part of your memories.** Both take the filters `read`
  takes: `--scope`, `--project`, `--category`, `--type`, `--source`,
  `--status` and `--origin`; without `--status`, every status counts. A
  filtered import skips a pattern whose supporting memories are neither in
  it nor already stored, and says how many it skipped. The summary gains
  `selected`, `skipped`, `links_outside` and, for a file that is itself a
  filtered export, `file_selection`.
- **Store privacy check.** `user-memory doctor` checks that only you can
  read the store, and when another account can, prints the command that
  fixes it. `user-memory secure-file PATH` makes a file or folder yours
  alone: mode 0600 (0700 for a folder) on macOS and Linux, an access list on
  Windows.
- **Backup commands on a client.** `user-memory backup list` and
  `backup now` on a client of a server print the exact command to run
  instead: with the installer's compose file when this machine runs the
  Docker server, else for the machine the client connects to.

### Fixed

- An export made after you forgot a memory's replacement now imports into a
  fresh store: the superseded memory keeps its link to the missing
  replacement, and the summary counts it.
- The restore commands `user-memory backup list` prints always quote their
  paths, as the hook commands do.
- When the daily backup failed during setup, for a store reached through a
  symbolic link, setup tried it again at once and reported the failure
  twice. It is now tried and reported once.
- Setup, doctor and uninstall no longer take a client that crashed while
  answering for one without user-memory: they report the failed query, and
  uninstall leaves that registration with what to run. A client command that
  fails without a word is reported with its exit status or signal.

## v0.6.1

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

- The store keeps its format, so nothing is migrated and nothing needs your
  input.
- Restart Claude Code and Codex, and start new sessions.
- Codex's hooks are unchanged, so Codex needs no new approval.

### Fixed

- Changing a memory no longer erases its evidence, which is often your own
  words. Before, `user-memory update`, and the update tool agents use,
  cleared the evidence whenever they changed anything besides the title
  alone, such as its content. The evidence now stays unless the change gives
  new evidence: `--evidence` (the tool's `evidence`) replaces it, and an empty
  value clears it. Confirming an observation keeps what was observed.

## v0.6.0

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

- Your store is upgraded in one step, with a backup beside it first. It gains
  a table for the duplicate settings of embedding models. Your memories come
  through unchanged, and nothing needs your input.
- Setup then makes the store's first automatic backup (see below).
- Restart Claude Code and Codex, and start new sessions.
- Semantic search with a model other than `qwen3-embedding:4b`:
  `user-memory doctor` asks you once to run the `user-memory embedding set …`
  command it prints, which sets up duplicate detection for that model.
- The installer keeps your semantic search choice. The Docker server's
  setting moves into `embedding.env` beside its `compose.yaml`.
- Codex's hooks are unchanged, so Codex needs no new approval.
- To go back to 0.5.0, use the backup the upgrade made (`.v4-<time>.bak`) as
  [roll back an upgrade](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#roll-back-an-upgrade)
  describes. The daily backups are copies of the upgraded store, which 0.5.0
  refuses.

### New

- **Daily backups.** The first change to your memories each day copies the
  store into a `backups` folder beside it, readable only by you, and the
  newest 7 are kept. A memory you forget stays in the backups until 7 newer
  daily backups replace them: a week if your memories change every day,
  longer if they change less often. Other writes never wait for a backup,
  and a failed backup never fails the change it follows.
  `user-memory backup list` shows them with the commands to restore one, and
  `user-memory backup now` makes one at once. `user-memory doctor` reports
  the newest and asks you to act when there is none, when it is over two days
  old while your memories changed, or when the last one failed. Uninstall
  keeps them with your memories, and `--purge` deletes them too.
- **Choose how to search by meaning.** For a server on this machine, the
  installer asks: Ollama on this machine (it lists the embedding models Ollama
  has, recommends `qwen3-embedding:4b`, and offers to install Ollama or
  download the model, asking first), another OpenAI-compatible endpoint with
  an API key saved readable only by you, or keywords only. Without a
  terminal, `--embed-model`, `--embed-url`, `--embed-key-file`,
  `--embed-dimensions`, `--no-embed`, `--install-ollama` and `--pull-model`
  give the same answers.
- **`user-memory embedding`.** `embedding set --url <address> --model <name>`
  checks the endpoint, sets up the model and embeds your memories again;
  `embedding show` says what is in use, and `embedding off` returns to
  keyword search. For the installer's Docker server it updates and restarts
  the server.
- **Any embedding model catches duplicates.** A model other than
  `qwen3-embedding:4b` is calibrated on example memory pairs that ship with
  user-memory, so record-time duplicate checks and review use it too. A model
  that cannot tell the examples apart still searches by meaning, and
  `embedding set` and doctor say so.
- **A server-only host.** `install.sh --server-only` sets up the Docker server
  on a host with no Claude Code or Codex, connects no agent there, and ends
  with how other machines reach it. Doctor on that host checks the server,
  its store and its backups.
- **New release notice.** `user-memory doctor` says when a newer release is
  out: ``user-memory 0.7.0 is available (this is 0.6.0): run the installer
  again``. It asks GitHub's releases page only, never during a session, and
  `user-memory setup --no-update-check` turns it off.
- **Any folder in `.user-memory`.** `@` lines and `user-memory project-id
  --include` take any path: relative ones with `..`, absolute ones, `~/` and
  links to folders.

### Fixed

- Review no longer suggests deleting a rule that two of your projects state
  when no global memory covers it. It lists such a rule as shared by those
  projects, which you may choose to make one global rule.
- Review's groups of related memories hold only memories that relate to each
  other, instead of chains of loosely linked ones. A group of duplicates or
  stale patterns too large to list says how many it left out.
- Text that starts with `-`, such as a Markdown list item, works as a value
  for `user-memory record` and `update`, as in `--content "- item"`.
- Setup and doctor work inside a git checkout that git cannot read, such as a
  worktree copied from another machine; doctor names that checkout in a note.
- A memory that was stored is never reported as failed when SQLite's
  follow-up copy of its log fails.
- When the Docker server on Linux cannot reach Ollama on this machine, the
  installer names the fix: let Ollama listen on the Docker bridge address.

## v0.5.0

### Upgrade

Run the installer again:

```bash
curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/install.sh | sh
```

- Your store is upgraded in one step, with a backup beside it first. Your
  memories come through unchanged, and nothing needs your input.
- Restart Claude Code and Codex, and start new sessions.
- On the command line, `user-memory record` now needs `--scope global` or
  `--scope project`.
- Still on 0.3? Upgrade through 0.4's titles step first:
  [upgrade from 0.3](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#upgrade-from-03-titles).
- Codex's hooks are unchanged, so Codex needs no new approval.
- To go back to 0.4.0, see
  [roll back an upgrade](https://github.com/l7aromeo/user-memory/blob/main/docs/upgrade.md#roll-back-an-upgrade).

### New

- **Projects without git.** A new project without a git remote can be named
  with `user-memory project-id --set <key>`, which writes the key to
  `.user-memory-key` in its folder.
- **Folders of repositories.** List the repositories under a parent folder in
  its `.user-memory`, one `@folder` line each, with `user-memory project-id
  --include <folder>` and `--exclude <folder>`. Sessions started there load
  their projects too.
- **Links.** An agent can link another repository to the conversation. Its
  memories stay loaded for that conversation through resume and compaction.
- **Moving a project.** When a project gets a git remote after it started
  under a key file, or when a repository is renamed or moves to another
  owner or host, `user-memory project move <old> <new>` moves its memories
  and links to the new key, after a backup.
- **What a session loads.** The session start names every project it loads,
  grouped by where each comes from. In a folder without a project, it names
  the repositories inside with their keys. Before a prompt, the agent is told
  when the loaded projects change.
- **Global memories need your yes.** An agent must ask before it records a
  memory that applies in every project.
- **A shared server from the installer.** `--local docker --allowed-host
  <host>`, and `--bind <address>` for a proxy on another machine, set up a
  server that all your machines reach through an HTTPS proxy.
- **Git ignore.** Setup adds `.user-memory` and `.user-memory-key` to your
  global git ignore, so they are never committed.
- **Steps for you, not errors.** Hooks Codex has not approved yet, a skill
  that setup did not install, a Claude Code setting that overrides the
  shared server in one folder, and a git ignore that lacks the two lines are
  now steps to take. `user-memory doctor` names each on an `Action needed:`
  line and exits with code 3; setup and the installer finish, and the
  installer lists the steps last.
- **Uninstall.** One command removes everything setup added and keeps your
  memories; `--dry-run` shows what it would do first, and `--purge` deletes
  the memories too, after an export:

  ```bash
  curl -fsSL https://github.com/l7aromeo/user-memory/releases/latest/download/uninstall.sh | sh
  ```

  `user-memory uninstall` does the same but keeps the binary and the Docker
  server.
- **User docs.** Guides for installing, projects, the command line, the
  server, troubleshooting and privacy are now in this repository's
  [docs](https://github.com/l7aromeo/user-memory/tree/main/docs).

### Fixed

- Correcting a memory keeps the conversations it came from, and adds the
  one that corrects it. When you restate a memory in full in a new
  conversation, the agent can make that conversation its only one instead.
- A session index too long for the session start lists what fits, rules
  first, and counts the rest of each group; global memories and the folder's
  own project stay whole when other projects load too.
- `user-memory index` says ``No memories match these projects and filters.``
  when the store holds memories but none match, instead of calling the store
  empty.
- `user-memory record` and `update` store a folder given as `--project`, such
  as `.`, as that folder's project key, never as the path.
- When `user-memory doctor` finds a problem, the installer still prints how
  to use and manage the server before it fails.

