# Troubleshooting

Start with:

```bash
user-memory doctor
```

It checks the store or server and everything setup installed
([the full list](cli.md#install-and-health)). It exits with code:

- 0 when all is well;
- 3 when nothing is broken, but something needs a step from you. That line
  reads ``action needed (below)``, and the step follows, last, on a line
  starting ``Action needed:``;
- 1 on an error, after printing the steps too.

## At session start

| You see | Meaning and fix |
|---|---|
| ``User memory unavailable: … Work without memory for now; tell the user once, and suggest they run user-memory doctor.`` | The server could not be reached or refused the request. The session continues without memory, and the agent tells you once. Run `user-memory doctor` for the reason. On a client of a memory server, the session still has its memory tools: once the server answers, the next call reaches it, and the first prompt after that gives the session the index session start could not (or a line saying to call `index`), once. |
| The agent does not mention user-memory | The session was resumed from before the install or an upgrade. Start a new session. Restart the agent once after an install. |
| The agent lacks a newer tool or option | The session started before an upgrade. Start a new session. |
| ``No project: this folder has no git remote and no .user-memory-key.`` | The folder has no project. Give it a key, list its repositories, or let the agent link them ([projects](projects.md)). |
| ``Raise with the user once this session: @web: no project (no git remote)`` | A folder listed in `.user-memory` has no project. Give it a remote or a `.user-memory-key`, or remove the line with `user-memory project-id --exclude web`. |
| ``from .user-memory-key, move pending:`` | The folder got a git remote after its key was set. Run the [project move](projects.md#when-a-project-gets-a-git-remote-project-move), then delete `.user-memory-key`. |

## From doctor

| You see | Meaning and fix |
|---|---|
| ``Action needed: Codex session hooks: Codex has not approved them yet, so they never run …`` or ``Action needed: Codex session hooks: they changed since Codex approved them, so Codex skips them …`` | Codex runs a new or changed hook only after you approve it: run `/hooks` in Codex and choose **Trust** for both user-memory hooks. Until then memory does not run in Codex. |
| ``Action needed: Skill: … was not installed by user-memory setup; remove it, or run …`` | Another skill named `user-memory` is in the way. Remove it, or keep it and run `user-memory setup --no-skill`, so setup leaves the skill out. |
| ``Action needed: Claude Code: a project-scope user-memory server overrides shared memory in …`` | A Claude Code setting in that folder replaces the shared server there; memory works in every other folder. Run the `claude mcp remove` command doctor prints, in that folder. The same holds for a local-scope one. |
| ``Action needed: Git ignore: … does not ignore …`` | Your global git ignore lacks `.user-memory` or `.user-memory-key`. Run `user-memory setup` again, or add the names it lists, one per line. |
| ``Action needed: Git ignore: core.excludesFile is set to an empty value, so git reads no ignore file …`` | Point `core.excludesFile` at a file, and add `.user-memory` and `.user-memory-key` to it, one per line. |
| ``Action needed: Automatic backups: none yet; run `user-memory backup now` `` | The store holds memories but has no [automatic backup](backup.md#automatic-backups), for example because its `backups` folder was deleted. Run `user-memory backup now` where the store lives. |
| ``Action needed: Automatic backups: the newest is … old though memories changed since; run `user-memory backup now` `` | Memories changed, but no backup was made for over two days. Run `user-memory backup now`; if it fails, the error says why. |
| ``Action needed: Automatic backups: the last one failed (…); fix the cause, then run `user-memory backup now` `` | The last automatic backup failed, for example because the disk is full or the `backups` folder beside the store is not writable. The message in brackets gives the cause. Your memories were stored; only the copy failed. |
| ``Cannot connect to memory server; check endpoint and access token`` | Check the address (`user-memory endpoint`), the token file, and that the server answers: `curl -fsS https://memory.example.com/`. |
| ``The memory server at … revoked this machine's token. Ask its operator for a new token file, then run the installer with --url … --token-file FILE.`` | The server's operator revoked this machine's token, or retired the shared token file it held. Ask for a new token file ([access tokens](server.md#access-tokens)) and run the installer with it. |
| ``This machine's token for … expired after 90 days unused. Ask its operator for a new token file, then run the installer with --url … --token-file FILE.`` | A token stops working after 90 days unused. Ask for a new token file and run the installer with it. |
| ``This machine's token for … expired on the date its operator set. Ask its operator for a new token file, then run the installer with --url … --token-file FILE.`` | The token was issued with `--expires`. Ask for a new token file and run the installer with it. |
| ``This machine's token for … is read-only; this needs a token with write access from the server's operator.`` | This machine reads and searches memories but cannot change them. Ask the server's operator for a token with write access. |
| ``The memory server at … answered but cannot serve requests now; its operator should read the server's log.`` | The server answered 503: it is up, but cannot check tokens, for example because its token registry cannot be read. Its operator finds the reason in the server's log. |
| ``The server's token registry cannot be read; the server's log says why and what to do.`` | The body of the server's 503, which any caller gets, so it names no file and no cause. The log line above it says which. |
| ``The server's token registry … cannot be read (…). Move it aside and issue each client a new token with `user-memory host token add`.`` | In the server's log, or from `host token` on its machine. The server answers 503 to every request that needs a token until `accounts.sqlite3` beside the store is moved aside. Then the shared token file works again, and each machine needs a new token. |
| ``The server's token registry … has schema version …, but this user-memory is older than it (it uses version …); update user-memory. The registry was left unchanged.`` | In the server's log, or from `host token` on its machine: a newer user-memory used the registry. Run the newer version on the server. |
| ``No client token has write access; add one with `user-memory host token add NAME` first, so the shared file is not the only way in.`` | `retire-shared` keeps a way to change memories: add a token with write access first. |
| ``… is not a token file (…), so it was left unchanged; give the shared token file that `host --token-file` names.`` | `retire-shared --token-file` was given a file that does not hold one token, and nothing changed. Give the file the server was started with. |
| ``… is a memory server on another machine; run user-memory host token there.`` | Tokens are issued on the machine that runs the server. |
| ``The Docker server's healthcheck still uses the shared token file; run the installer again, which updates it, then retire the shared file.`` | The installer that set the server up wrote a healthcheck that needs the shared token. Run the installer again, then `user-memory host token retire-shared`. |
| ``The memory store cannot be opened; the server's log says why.`` | The server's `/` answers 503, and the Docker server turns unhealthy, while its store cannot be opened. The log (`docker compose … logs memory`) gives the reason. |
| ``The memory server at … did not answer; the call may not have completed. Before repeating a write, search for it.`` | The server couldn't be reached for that call, stopped during it, or took it and gave no answer within 150 seconds. The connector answers the call with an error, keeps the agent session alive, and reconnects on the next call. A write may have reached the server before it stopped, so the agent searches for it before repeating it. |
| ``The memory server at … did not answer … within … s; it may have completed it. Search for it before repeating it.`` | A CLI `record`, `update`, `forget` or `import` through a memory server got no answer within 150 s: the server's waits for one call (90 s at most), its work and the network. The server may still have done it, so search for the memory before running the command again. |
| ``The memory server at … did not answer … within … s.`` | Another CLI command through a memory server got no answer in that time. The server may be stopped, stalled or unreachable; `user-memory doctor` checks it. |
| ``The memory server at … refused this machine's access token (…); the call was not run. Tell the user the token in that file needs replacing (user-memory doctor shows it); don't open the file.`` | The server answered, but not with this token: the token file names one the server doesn't accept, for example after the server's token was replaced. Put a token the server accepts in the file in brackets, or ask the server's operator for a new one; `user-memory doctor` shows which file. The agent tells you and never opens the file, so the token stays out of the conversation. The session stays up and the next call tries again. |
| ``… has schema version …; run the installer again …`` | The store needs an upgrade. Run the installer again on the machine that runs the server ([server upgrade](server.md#upgrade)). |
| ``… this user-memory is older than the store …`` | Your client is older than the store. Run the installer again; a session from before 0.10.0 needs its agent restarted. |
| ``user-memory … replaced the binary this session runs (…), but …`` | The binary was replaced by one that can't take over the open session: an older version, or one that can't continue its protocol. The session keeps the version it has. Restart the agent to run the installed one ([open sessions](upgrade.md#open-sessions)). |
| ``user-memory was replaced on disk, but the new binary can't take over this session (…)`` | The new binary didn't run, or can't take a session over; the brackets say which. The session keeps the version it has. Run `user-memory doctor`, then restart the agent. |
| ``Action needed: Search index: built by another version of user-memory, …`` | The keyword index was made by a version that stems words differently, so search reads every memory, which is slower on a large store but finds the same. Run `user-memory reindex` where the store lives; the installer and `migrate` rebuild it too. |
| ``Action needed: Guards: the guard of memory … can't be used (…), so no step that breaks it is held back; …`` | Another program changed the memory's [guard](memory-model.md#guards) in the store; the brackets say what is wrong with it. The memory itself is fine. Ask an agent to write it a new guard. |
| ``Database health check failed: …`` | The store is damaged. Run `user-memory repair` where the store lives. It backs the store up, rebuilds its indexes and checks it again. Keep the store on a local disk: a network share (NFS, SMB) cannot share its write-ahead log between processes. |
| ``Action needed: Git ignore: … is a symbolic link; user-memory leaves it and its target as they are …`` | Add `.user-memory` and `.user-memory-key` to the file it names yourself, one per line. Setup says the same when it runs: ``Git ignore: not written …``. |
| ``Git ignore: this repository tracks …; an ignore rule does not untrack it`` | An ignore rule never untracks a committed file. `git rm --cached <file>` stops tracking it and keeps your copy. |
| ``Project: the .user-memory-key key … differs from the git remote's key …`` | Run the `user-memory project move` command it prints, where the store lives, then delete `.user-memory-key`. |
| ``user-memory … is available (this is …): run "user-memory upgrade"`` | A newer release is out. [Upgrade](upgrade.md) when it suits you; `user-memory setup --no-update-check` stops the notice. |
| ``user-memory upgrade changes this machine; without a terminal to confirm, it also needs --yes. Nothing was changed.`` | `user-memory upgrade` asks before it changes anything, and an agent's shell or a script has no terminal to ask on. Run it in a terminal, or add `--yes` once you've decided to upgrade. |
| ``This user-memory wasn't installed by the installer, so upgrade can't tell how to upgrade it; upgrade it the way it was installed.`` | There is no saved setup beside the binary: a `cargo install`, a copy by hand, or the binary inside a container. Upgrade it as you installed it. |
| ``The memory server at … can't be reached, so its version is unknown; nothing was changed.`` | A client upgrades to its server's version, which it asks the server for. Check that the server answers, then run the upgrade again. |
| ``The memory server at … runs …, which isn't a release; this machine stays at ….`` | The server runs a build that has no release to match, or no build for this machine. Upgrade the server to a release first. |
| ``Action needed: Delivery index: … still holds removed words because another program has it open; close that program, then run …`` | A forget, an update or an import removed words that this delivery file still holds, and another program, often a virus scanner or a backup tool, keeps the file open, so it can't be deleted. Recall skips the file. Close that program, or wait for it to finish, then run `user-memory doctor` again ([storage](storage.md#a-delivery-file-another-program-holds)). |
| ``Action needed: Store privacy: other accounts on this machine can read …`` | Another account on this computer can read your store, for example a store you placed in a shared folder. Run the command the line names: `chmod 600` on the file on macOS and Linux; on Windows, `icacls` shows who can read it, and the second command it names makes it yours only. |
| ``Action needed: Claude Code … is older than …, which runs user-memory's Windows hooks; run `claude update` `` | Windows only. user-memory's Claude Code hooks need Claude Code 2.1.139 or later, which runs them without a shell. Run `claude update`, then start a new Claude Code session. Setup already wrote the hooks, so you don't need to run it again. |
| ``Cannot read Claude Code's version from `claude --version` …`` | Windows only. Doctor could not tell which Claude Code is installed; the part in brackets, when there is one, shows what `claude --version` printed. Run `claude --version` yourself, and if it fails or shows a version older than 2.1.139, run `claude update`. |
| ``Action needed: Embedding: … is not calibrated …`` | The model was chosen by hand or by an older version, so this store has no duplicate cutoffs for it yet. Run the `user-memory embedding set …` command it prints. |
| ``Duplicate detection: keyword only; … cannot separate the labelled pairs`` | Nothing is broken: this model searches by meaning, but cannot tell duplicates from related memories, so duplicates are caught by their words. Choose another model with `user-memory embedding set` if you want both. |
| ``Embedding endpoint refused the request`` followed by ``The endpoint said: …`` | The embeddings endpoint answered with an error, and the line after its HTTP status is its own reason, cut to 300 characters, with your API key masked as `[key]`. A model the endpoint does not have, a wrong API key, a rate limit or a broken Ollama install each say so there. Fix that, then run the `user-memory embedding set …` or `sync` command again. |
| ``No saved setup beside this binary to keep the embedding setting in. …`` | `embedding set` or `off` ran where no setup was saved, such as inside the installer's Docker server, and changed nothing. Run it on the machine that runs the container, which keeps the setting in `embedding.env` and recreates the container; for a store on this machine, run `user-memory setup` first. |
| ``Project: git cannot read the checkout at …/.git …`` | The folder's git checkout is broken, often a worktree copied from another machine whose `.git` file names a folder that is not there. Repair it with git, or delete that `.git` file if the folder is only a copy. Setup and doctor still run there. |
| The rules were not written to an instruction file | The file is a symbolic link, a `rules/user-memory.md` you wrote yourself, or a Codex file whose markers do not pair up. user-memory leaves such a file alone. The index still lists your rules at session start. |

## When installing

| You see | Meaning and fix |
|---|---|
| ``Added … to your PATH; open a new terminal to use user-memory`` | Windows: terminals opened before the install keep the old PATH. Open a new one. |
| The Windows installer says Windows did not run the downloaded `user-memory.exe` | Smart App Control or an antivirus blocked the unsigned binary. Its SHA-256 matched the release, which the installer checked first. Allow it, or [check the hash yourself](install.md#install-on-windows), then run the installer again. |
| ``Still to do before memory works everywhere:`` | The install worked. The lines below it are steps only you can take, such as approving the hooks in Codex. |
| ``The install finished, but doctor found a problem (above)`` | Something is broken. Fix what doctor printed above, then run `user-memory doctor` again. |
| ``semantic search was not changed (above), though everything else is installed`` | The embeddings endpoint did not work: often Ollama not running, or a model it does not have. Fix what it printed, then run the `user-memory embedding set …` command it names. With the Docker server on Docker Engine on Linux, the message also names the Docker bridge address, such as `172.17.0.1`: the server reaches Ollama there, while Ollama listens on `127.0.0.1` by default. Set `OLLAMA_HOST=172.17.0.1:11434` for the Ollama service, restart Ollama, then run the command ([semantic search](server.md#semantic-search)). |

## When upgrading

| You see | Meaning and fix |
|---|---|
| The upgrade stops and lists memories without titles | An upgrade from 0.3. See [titles](upgrade.md#upgrade-from-03-titles). |
| ``checking the store ended with …, so Docker or the store may be failing; the server keeps running the previous version …`` | The installer's Docker upgrade checks the store in the new image before it stops the old server, and that check failed for a reason other than titles. Nothing was changed. Docker's own message, if it printed one, is above; the message says how the check ended: an exit code, or a signal such as `SIGKILL` when the system stopped it. Fix that (is Docker running, is there disk space?), then run the installer again. |
| ``… is damaged`` | Nothing was changed. Run `user-memory repair`, then upgrade again. |
| ``… needs schema version … Move it aside`` | The store is too old to upgrade in place. Ask your agent: "upgrade my memory store". The skill walks you through export, a fresh store and import. |
| On Windows, the upgrade or setup stops with Cannot install and the binary's path, caused by: The process cannot access the file because it is being used by another process. (os error 32) | Another program, such as an antivirus or a backup tool, kept the user-memory binary open longer than the 5 seconds the replacement waits. The earlier version is still installed. Run `user-memory upgrade` or setup again; if it keeps happening, close the program that holds the file. If the message also says the earlier binary could not be put back, rename the file it names as it says, then run setup. |

## When uninstalling on Windows

| You see | Meaning and fix |
|---|---|
| A `Left:` line saying the binary is in use by a running agent session | Windows deletes no program a running session uses. Close Claude Code and Codex, then delete the file it names, or run the uninstaller again. |

## Memories

| Problem | Fix |
|---|---|
| The agent recorded something wrong | Ask it to update the memory, or run `user-memory update <id> --content …` with the id the index shows. |
| The same thing is stored twice | Ask: "review my memories". |
| A conversation taught the agent things you do not want kept | Ask: "forget what we discussed in that chat", or run `user-memory forget --origin <origin>`. Without the session hooks its memories have no origin: forget each by its id. |
| Search finds only memories that share your words | Semantic search is off. See [semantic search](server.md#semantic-search). |
| The agent asks before recording something as global | Since 0.5 it must. Say yes only if it holds in every project; otherwise ask it to record the memory for this project. |
| A session in a parent folder does not see a repository's memories | List the repository with `user-memory project-id --include <folder>`, or ask the agent to link it ([projects](projects.md)). |
| `record` on the command line says `--scope` is missing | Since 0.5, give `--scope global` or `--scope project --project KEY`. |
