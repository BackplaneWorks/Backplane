# Git

The module:
- `native/host/src/files/git.rs`: the hub's own git, run as a subprocess (the older `src/core/diff` diff parser is gone with the Bend tree; its Rust replacement is unverified).
Earlier text names it `src/server/git`. Arguments are always an argv list, never a shell line.

Every IO action returns text:
- the result, or
- `""` when there is nothing to report, or
- `error: <git output>`.

`Git.failed(s)` tells whether an answer reports an error. That includes a failed step inside a multi-line stacked action.

## Diffs

```
DLine{kind: U32, text, old_no: Nat, new_no: Nat}   kind: 0 context, 1 add, 2 del, 3 meta
DHunk{header, lines: List<&2, DLine>}
DFile{old, new, status, hunks: List<&2, DHunk>}   status: modified | added | deleted | renamed | copied
DStats{files, adds, dels}

Diff.parse(text) -> List<&2, DFile>
Diff.stats(fs) -> DStats
Diff.summary(fs) -> String       "3 files, +12 −4"
Diff.binary(f) -> Bool
Diff.lines(text) -> List<&2, String>
```

- Paths drop the `a/` and `b/` prefixes. `old` and `new` both hold a path, even for an added or deleted file; `status` says which case it is.
- Line numbers:
  - Context lines carry both numbers.
  - Added lines have `old_no = 0`.
  - Deleted lines have `new_no = 0`.
- `\ No newline at end of file` becomes a meta line.
- A binary file has a single hunk with an empty header, whose meta line is git's `Binary files ...` line.
- The parser counts the lines each hunk header promises, so a deleted line that starts with `-- ` is not mistaken for a file header.
- Parsing makes one tail-recursive pass over the lines.

## Repository

```
Git.is_repo(cwd) -> IO(Bool)
Git.root(cwd) -> IO(String)          "" outside a repository
Git.branch(cwd) -> IO(String)        "" when HEAD is detached; works on an unborn branch
Git.status(cwd) -> IO(String)        git status --porcelain=v1 --branch -uall
Git.Status.parse(text) -> GStatus{branch, ahead: Nat, behind: Nat, changed: Nat, files: List<&2, String>}
```

## Branches and worktrees

```
Git.branch.sanitize(s) -> String
Git.branch.temp(seed: Nat) -> String                   backplane/<8 hex>
Git.worktree.path(base_dir, repo_name, branch) -> String
Git.worktree.create(repo_cwd, base_dir, repo_name, branch, base_branch) -> IO(String)
Git.branch.rename(cwd, old, new) -> IO(String)
Git.worktree.remove(repo_cwd, path) -> IO(String)
Git.worktree.remove_force(repo_cwd, path) -> IO(String)
```

- `Git.branch.sanitize(s)` gives a lowercase name built from `[a-z0-9._/-]`. Any other character becomes `-`. Each run of separators collapses to one: `/` wins over `-`, and `-` wins over `.`. So `..`, `//`, `/.` and `-/` cannot appear. The name has no leading or trailing separator and is at most 64 characters. The result is `""` when nothing is left.
- `Git.branch.temp(seed)` hashes the seed with murmur3's 32-bit finalizer.
- `Git.worktree.path` answers `<base_dir>/worktrees/<repo_name>/<branch with / as ->`. Threads use `Git.thread_wt` instead (below).
- `Git.worktree.create` runs `git worktree add -b <sanitized branch> <path> [base_branch]` and answers the path. To get a fresh branch, pass `Git.branch.temp(seed)`.
- `Git.branch.rename` sanitizes `new` and answers the new name.
- `Git.worktree.remove` answers `""`. Git refuses to remove a worktree that has changes.
- `Git.worktree.remove_force` removes the worktree even when it has changes.

## Thread worktrees

```
Git.thread_wt(project_dir, carry, branch) -> IO(String)     the thread's directory, "skip: <why>" or "error: ..."
Git.thread_wt.again(project_dir, branch) -> IO(String)      the same, on a kept branch
Git.thread_wt.path(top, branch) -> String                   <top>/.backplane/worktrees/<branch with / as ->
Git.exclude(cwd) -> IO(String)                              /.backplane/ in <common git dir>/info/exclude, once
Git.skipped(s) -> Bool
```

- Every new thread gets a worktree of its project's repository on a fresh `backplane/<8 hex>` branch from upstream: origin's default branch (`origin/main`), fetched first, with no tracking so a push never goes to main. Without an origin it starts from HEAD (the thread setting `thread.env`: `auto`, the default, or `worktree`; `local` works in the folder). The first message names the branch.
- The thread waits for that fetch until 5 s after it began (`commands/fetch.rs`), or 2 s when the last fetch there took longer than 5 s or never ended. Then it starts from the commit the last fetch left, and says so in the thread with how old that is, when FETCH_HEAD or the branch's reflog tells. The fetch goes on for the next thread, 30 s in all, one at a time per repository and branch, and never moves a thread that has started. A fetch that fails within that time gives the last fetched one without a line, as offline; one that fails later is only in hub.log. A branch never fetched is waited for.
- The worktree lives in the repository, under `.backplane/worktrees/`, listed in `info/exclude` (not `.gitignore`), so the folder's status, file list and checkpoints never see it. A project that is a folder inside a bigger repository works at the same place in its worktree.
- No repository, or no commit yet: the thread works in the project folder (`WorktreeSkipped`). Until the worktree job of a new thread has ended, no turn of the thread starts: the message is stored, the thread shows running, and Stop ends the wait (`Actor::own_folder`). After 10 s the thread says what it waits for; after 10 min, or when the worktree could not be made in a repository, the turn fails and says why, and nothing starts in the project folder unless the message is sent again. A hub that ended in the middle makes the worktree at its next start.
- A hardware project (KiCad files in the project folder) brings its uncommitted code into the new worktree: changed and untracked files (not ignored ones, and never design files, below), and deletions. Such a worktree starts from HEAD instead of upstream, since the carried files were made against it. A software project starts clean from upstream.
- The viewer shows the selected thread's worktree, except a hardware project's design, which it always shows from the main checkout (below).

## Design files on main

**KiCad work commits straight to main; firmware and other software keep worktrees.** The split is by file type, not by project, since one repository often holds a board and its firmware (`native/host/src/kicad/canonical.rs`, `native/host/src/agents/design.rs`).

- Design files (`canonical::is_design`): `.kicad_pcb`, `.kicad_sch`, `.kicad_pro`, `.kicad_prl`, `.kicad_sym`, `.kicad_mod`, `.kicad_dru`, `.kicad_wks`, `fp-lib-table`, `sym-lib-table`, anything in a `*.pretty/` or `*.3dshapes/` folder, `.step`/`.stp`/`.wrl`/`.FCStd`, everything under `mech/` and `mfg/`, `*.fab.json`, and `<file>.backplane.json` companions. KiCad's scratch (`-backups/`, `.lck`, `fp-info-cache`, `_autosave-`) is neither. Everything else (firmware/, src/, Cargo, CMake, Zephyr trees, scripts, docs) is code.
- A hardware project is one with a `.kicad_pro` up to four folders down, or a board or schematic in its root (`canonical::hardware`).
- **Two working directories.** A new thread in a hardware project still gets its worktree and branch, but it works in the project's main checkout (its `cwd`): kicad-cli, FreeCAD scripts, `viewer_show` and relative `mech/` paths all land on the one real copy. The setting `kicad.main.<thread>` = `on` marks it (`World.cwd`). Its worktree holds its code: every tracked design file there is marked `skip-worktree` in that worktree's own index and removed from its folder (`canonical::strip_design`; the repository's config is not touched), so a board cannot be edited there by mistake and git sees nothing changed. The system prompt names both folders and the branch: design files in the main checkout, code in the worktree, which lands on main the normal way (Merges). A thread that touches both uses both.
- **Commits to main.** At each turn's end, and after each `kicad_ipc` SaveDocument, the hub commits the design files changed in the main checkout straight onto its branch as one commit whose subject says what changed and whose body says who and why (#1188; before, the subject was `design: <thread title> (<thread>)`, the title being the thread's first message, and nothing read it back). The subject is one line of at most 72 characters (`canonical::describe`, `compose`): `design: main.kicad_pcb: 12 tracks added, 1 footprint changed`, else the first file's words and a count, else the file names and a count; every file's words are in the body when the subject cannot hold them. A board's or schematic's items are those #1163's `count_items` counts (`snapshot::items`, one scan of each version), matched by their own uuid so a moved track is `changed`, items with none by their text; any other file is `added`, `changed` or `removed`. The summary never fails or holds up the commit: past 64 MB of board and schematic text (`SUMMARY_MAX_BYTES`), past 1.5 s (`SUMMARY_MAX_MS`), or on any read error, the files are named only. The body: `Recorded by Backplane at the end of an agent's turn, in the thread "<title>".`, then the trailers `Backplane-Thread: <id>` and `Backplane-Recorded: turn|save|bring-back` (`git log --format='%(trailers:key=Backplane-Thread,valueonly)'`). With the repository's own git identity (`canonical::commit_design`: `git add` then `git commit --only` of those paths, so nothing else staged there is swept in; never in a worktree, never on a detached HEAD). A code file changed in the main checkout is never committed this way: it stays uncommitted for the person to see. The commit stays local unless Settings > Projects and git > Push commits to the remote automatically is on (`git.auto_push`, off by default from 0.16.1, #1171; `settings/autopush.rs`): then, when the branch has an upstream, it is pushed (fast-forward only; a refused push is said in the thread, nothing is forced). With it off, the project's page shows `N commits not pushed to <upstream>` with Push (`project.push {project}`: the main checkout's branch to its upstream), so pushing is one deliberate press. An install from before 0.16.1 gets it off too, and a one-time notice (`git.auto_push.notice`: `due` on the first start of an existing home whose setting was never chosen, `closed` once Settings or Close is pressed; a new home, or one where the setting was already set, `none`). Nothing else pushes on its own: Commit & push, PR and a release's Publish are presses. Each commit is a `git` line in the thread. The design history steps (below) still record each tool call.
- **Keep Backplane's commits off my branch** (Settings > Projects and git, `git.off_branch`, off by default; #1188, `settings/offbranch.rs`). Off, everything above is unchanged. On, the hub still records every change, but never on the person's branch, index or work tree: the design commit goes on `refs/backplane/design/<branch>` (`snapshot::record_on_ref`, as Backplane, through a private index; it grows on its tip while HEAD is an ancestor of it, and once the person commits, the next one starts from their commit with the old tip as a second parent, so nothing recorded becomes unreachable; it has a reflog), the turn snapshots of a repository Backplane made go on `refs/backplane/snapshots/...` as they already do in the person's own repositories, and such a repository's first commit is `refs/backplane/first` (the branch left unborn). These commits too are the repository's own git identity (Backplane's only where git has none) and run no hooks. The thread line says `Recorded N design files on refs/backplane/design/main as <c> (your branch is untouched; commit when you choose)`. These refs are never pushed: auto-push and the page's Push push the branch only, and with the option on the branch has nothing of Backplane's. A detached HEAD is never committed onto (as before, the turn says so); with the option on its changes go on `refs/backplane/design/detached`. A renamed branch starts a new ref under its new name from HEAD; the old ref keeps its chain. Turning it on mid-project leaves the commits already on the branch as they are and starts the ref from HEAD; turning it off leaves the ref as it is, and the next design commit on the branch carries every design change not yet on it (the ref's included), so nothing is lost, and the ref's last commits and that one branch commit hold the same files. What the option gives up: the design files stay where they are (the main checkout's, which the viewers follow), so the person's branch shows them as modified, the agent's changes uncommitted in the work tree until the person commits them (`git log` on the branch does not show them; `git log refs/backplane/design/<branch>` does); the project page's `N commits not pushed` and Push, and auto-push, see only the person's own commits; and in a folder Backplane made a repository, the branch has no commit until the person makes one, so new threads there work in the project folder instead of a worktree (git needs a commit to branch from). /restore, the snapshots, the per-thread checkpoints and the KiCad history bar (its own `.backplane/history.git`) do not use the branch or the design commits (#1163's restore offer compares the turn's snapshot ref with the work tree, before the turn's design commit) and work the same; `kicad_bring_back` commits through `commit_design`, so it follows the setting.
- **One writer per document.** Each board and schematic has a named lock (docs/locks.md), `kicad-<stem>-<pcb|sch>-<digest8>` (`canonical::doc_lock`); the prompt names them. Only the thread holding that lock may write the document through `kicad_ipc` or `files_write`. The `SaveDocument` command requires the lock. The [listed reads](COPY-GUARD.md), including `SaveDocumentToString`, do not. Other threads can report the lock holder and keep reading, or queue with `lock_acquire` and end their turn until the grant message wakes them. Writes from the agent's own shell cannot be intercepted; the prompt asks it to hold the lock first. The locks show where every named lock does (the Subthreads panel's Release/Cancel, `lock_list`, the phones' Locks strip). A thread's document locks are released when its turn ends (`Agents::doc_locks_free`, from the turn's end jobs); a document another thread holds is left out of the turn's commit for that thread's own. A holder with no turn running and no work of its own for 45 s (it went idle, or the hub or its agent crashed while it held the lock) loses it on the locks tick, and the next in line is granted (`design::doc_lock_idle`); an archived or deleted holder goes at once, as with any lock.
- **Viewer and Open in KiCad** always use the main checkout's files for a hardware project, whichever worktree the thread has (`canonical::design_root`). A design path an agent names inside a worktree (`kicad_ipc`, `viewer_show`, `kicad_export10`, `files_read`/`files_write`) resolves to the main checkout's copy (`canonical::route`); renaming or deleting the project's canonical documents through the file tools is refused.
- **Older hardware worktrees** (made before this, without `kicad.main`) keep working where they are and are never changed silently. At the next message, a thread whose worktree has design files that differ from the main checkout's gets one line saying which and how to bring them back (`kicad.offer.<thread>`). When the person agrees, the agent calls `kicad_bring_back` (without `mode` it only lists; with `mode: "apply"`): main's copies of those files and the worktree's go to `<main>/.backplane/backup/<stamp>-<thread>/main/` and `/worktree/` first, the worktree's files are copied into the main checkout and committed to main, the worktree is stripped of design files, and the thread works in the main checkout from then on. A document another thread holds is not overwritten.
- Tests: `settings::autopush` (`an_upgraded_install_gets_off_and_the_notice_once_a_new_one_neither`, `the_migration_sets_off_and_shows_the_notice_once_across_restarts`), `kicad::canonical` (`a_mixed_repo_keeps_the_board_on_main_and_the_firmware_in_the_worktree`, `a_document_another_thread_holds_is_left_for_it_and_main_pushes_to_its_upstream`, `with_auto_push_off_a_turn_commits_locally_and_pushes_nothing_until_push_is_pressed`, `by_default_a_turn_commits_on_the_branch_with_a_subject_that_says_what_changed`, `keep_off_my_branch_records_every_change_on_backplanes_ref_and_never_touches_the_branch`, `a_design_commit_subject_says_which_items_changed`, `a_subject_is_one_line_of_72_characters_and_the_rest_goes_in_the_body`, `a_detached_head_is_never_committed_onto_and_kept_off_the_branch_is_recorded_on_its_own_ref`, `the_thread_is_a_trailer_and_the_commit_is_the_repositorys_own_identity_on_or_off_the_branch`, `summary_time_on_a_large_board` (ignored; `BP_SUMMARY_BOARD=<board>`), `an_older_worktree_brings_its_board_back_with_a_backup`, `design_files_are_told_from_code_by_type`) `files::snapshot` (`keep_off_my_branch_leaves_a_repository_backplane_made_unborn_and_snapshots_and_restore_still_work`), `present::settings` (`projects_and_git_offers_auto_push_off_by_default`: both options off) and `agents::tests` (`a_kicad_write_needs_the_documents_lock_and_names_its_holder`: two threads on one board; `a_document_lock_held_by_a_crashed_or_idle_thread_is_cleared`).

Removal (`M.Worktree.drop`, laws `worktree_kept_*`, `worktree_dropped_*`):
- A worktree goes once its thread is idle and settled for `worktree.days` (default 3, since it settled), hidden (archived or deleted) that long since its last activity, or settled by a merge (at once, on the next tick).
- Never while a turn runs or something waits on the user, never while the thread is active, pinned or snoozed, and never a directory outside `.backplane/worktrees/`.
- First a checkpoint of the worktree is taken, then `git worktree remove --force`; the branch stays (`WorktreeRemoved`).
- A message to such a thread makes the worktree again from its branch, restores that last checkpoint, and then runs (law `worktree_revives`). A hardware thread's code worktree is made again from its branch, without design files, before its turn (`Agents::design_ensure`); its turn checkpoints are of the code worktree.

## Landing (this repository)

Upstream main (`origin/main`) is the one main. Local `main` only ever follows it; it is never ahead.

`scripts/land.sh`, run from a lane's worktree on its branch with everything committed, is the only way work reaches main:
1. `git fetch origin main`;
2. `git rebase origin/main` (a conflict aborts the rebase and stops: resolve it by hand, then land again);
3. `scripts/check-author.sh origin/main..HEAD`;
4. free space first: the repo's disk and the tests' scratch (`$TMPDIR`, `~/.cache`) each need `LAND_MIN_FREE_GB` (10); less fails at once with `land: FAILED: only N GB free on /, need M: clean up` rather than as a dozen unrelated "No space left on device" test failures; then the tests, `scripts/dev-build.sh --gate --no-cut` (`LAND_TEST` replaces the command); a tree that already passed (`<git-dir>/land-tested`) is not tested again;
5. `git push origin HEAD:main`, a fast-forward, never forced. Rejected because origin moved: back to 1, at most `LAND_TRIES` (3) times;
6. local `main` fast-forwards to what was pushed (in the checkout that has it out).

Every failure prints `land: FAILED: <why>` and exits non-zero; nothing is half-landed: either origin has the commits and local main follows, or nothing moved.
The main hook (`scripts/main.hook`, the reference-transaction hook) refuses any move of local `main` to a commit that is not on `origin/main`, so a hand merge into main fails at once. `scripts/main-build.sh` builds only `origin/main` (it fetches every minute), so nothing unpushed reaches the app.

`scripts/install-hooks.sh` sets the repository identity to `i2cjak <231940135+i2cjak@users.noreply.github.com>`. `scripts/land.sh` requires this exact author and committer for each commit in `origin/main..HEAD`. The shared checker (`scripts/check-author.sh`) also accepts jlcjak's `206324213+jlcjak@users.noreply.github.com` and the additional address listed in `scripts/check-author.sh`, as author and committer. GitHub's `noreply@github.com` is accepted only as committer. Other addresses are refused for new commits. The installer keeps this checker beside the hooks in the common git directory, so every worktree uses the installed rule even while its checkout is stale. The checker skips published history reachable from `origin/main`.

To update the hooks for an existing checkout and all its worktrees without changing its working files, run this from a worktree (fetching with the old hook is safe; it checks local main):

```sh
bash -c 'set -euo pipefail; . scripts/lib-bptmp.sh; d=$(mktemp -d "$BP_TMP/hooks.XXXXXX"); trap '\''rm -rf "$d"'\'' EXIT; git fetch origin main; git archive origin/main scripts | tar -x -C "$d"; sh "$d/scripts/install-hooks.sh"'
```

## GitHub accounts

gh may be logged in to several accounts per host (`gh auth login` more than once). Backplane runs every gh call (listing merged pull requests, `gh pr create`) as the repository's account, and never switches gh's active account.
- The first account tried: the one in the repository's git config `backplane.ghuser` (set it by hand to choose), else the one named like the remote's owner (`origin`, else the first remote), else gh's active one. The other logged-in accounts on that host follow (laws `gh_pick_*`, `gh_order_first`, `gh_without_drops`).
- The next account is tried only when GitHub refuses the call (401/403/404, "Could not resolve to a Repository", "Resource not accessible", ...). Any other failure, such as a pull request that already exists, is the answer. An account that worked after another was refused is saved as `backplane.ghuser`.
- With one account, or none, or a token already in the environment, gh runs as it is. The same goes for a remote that is not on a GitHub host.
- A token never goes on a command line, where any user on the machine could read it. `sh` fetches it with `gh auth token --hostname H --user U` and exports it as `GH_TOKEN` (`GH_ENTERPRISE_TOKEN` for GitHub Enterprise hosts) for that one command. Nothing prompts: `GH_PROMPT_DISABLED`, `GIT_TERMINAL_PROMPT=0`.
- Pushes run as your git is set up. Only when an https push is refused, it runs again through gh's credential helper (`-c credential.helper=!gh auth git-credential`) with each account in turn. SSH remotes are left to your keys.
- Accounts come from the gh config of the user the server runs as (`GH_CONFIG_DIR` is honoured).
- Test: `test/gh_test`, and `test/native/gh_test` (a fake gh with three accounts, or the real one, read-only).

## Merges

- Each minute, a project with threads on the active or pinned shelf that have a branch asks `gh pr list --state merged --json headRefName,url` (one call per project, 30 s timeout). A thread whose branch shows up settles (`ThreadMerged`, kept as the setting `merged.<id>`), with a note linking the pull request.
- A merge settles a thread once (law `merge_once`): brought back, it stays back. Without `gh`, its login or a GitHub remote, nothing happens.

## Checkpoints

```
Git.checkpoint.ref(thread_id, n) -> String
Git.checkpoint.capture(cwd, thread_id, n) -> IO(String)        the commit id
Git.checkpoint.diff(cwd, thread_id, from_n, to_n) -> IO(String) unified diff text
Git.checkpoint.diff_worktree(cwd, thread_id, n) -> IO(String)   checkpoint n vs the files now
Git.checkpoint.revert(cwd, thread_id, n) -> IO(String)          "" when done
Git.b64url(s) -> String                                         base64url, no padding
```

Ref layout:

```
refs/backplane/checkpoints/<b64url(thread_id)>/turn/<n>
```

- Turn 0 is the state before the first turn. Capture it when the thread starts, then capture turn n after each turn.
- Each checkpoint is a commit object:
  - authored by `Backplane <backplane@localhost>` and unsigned;
  - its parent is turn n−1 when that checkpoint exists;
  - it is pointed to only by its hidden ref, so no branch moves and no commit lands on the user's branch.

How a capture works:
- The work tree is staged into the thread's own index file, `<git-dir>/backplane-<b64url(thread_id)>.index`. Git runs as `env GIT_INDEX_FILE=<idx> git add -A`, which picks up tracked and untracked files but respects `.gitignore`.
- `git write-tree` turns that index into a tree.
- `git commit-tree` makes the commit, and `git update-ref` points the hidden ref at it.
- In a worktree, `<git-dir>` is that worktree's private git directory.

`diff_worktree` snapshots the current files the same way and diffs the checkpoint against that tree, so untracked new files show up.

How a revert works:
1. It syncs the thread index with the current files (`add -A`).
2. It runs `read-tree -u --reset <checkpoint tree>`. Files that differ are restored. Files the checkpoint lacks are deleted if they are tracked, or untracked and not ignored.
- Ignored files are never in that index, so they are never touched.
- HEAD, the branch and the real index do not move.

All diffs use `-c core.quotepath=false diff --no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/ -M`.

## Design steps

```
Git.step.capture(cwd, thread_id) -> IO(String)   the capture's output, "" when nothing changed
Git.refs(cwd, thread_id) -> IO(String)           git dir, top, then "kind\tlabel\tcommit" lines
Git.show(git_dir, "<commit>:<path>") -> IO(Maybe<String>)
Git.version(path) -> IO(List<U32>)               a live file, or a file in a commit
```

Ref layout: `refs/backplane/checkpoints/<b64url(thread_id)>/steps`, one ref whose history is the thread's steps.

- After each tool call, and when a turn starts and ends, the hub asks for a step (job `step`, its `a` the tool call or message it follows).
- One `sh` script stages the thread's `.kicad_sch` and `.kicad_pcb` files (a hardware thread's are the main checkout's) (not KiCad's autosaves or backups; tracked ones even when ignored) through the thread's own index (`<git-dir>/backplane-<b64>.steps.index`), and when that tree differs from the last step's, commits it with the last step as parent. `update-ref` checks the old value (a new ref is made with `update-ref --stdin`'s `create`), so two captures cannot fork the chain; a lock directory holding the owner's pid makes them take turns, and a dead owner's lock is cleared.
- A folder outside git keeps its steps in `<folder>/.backplane/history.git` (its `info/exclude` lists `/.backplane/`), made only when the folder has KiCad files, never for `/` or the home folder.
- The output is the commit, the step before (`""` for the first), the git dir, the top, then git's `-z` name-status of the files changed. The server logs it as an Act of tone `step`.
- A capture runs beside the agent, not before it: two quick edits may share a step.

`history.refs` answers what a file may be compared with: the git dir and top as the capture finds them, `HEAD`, the 40 newest branches, the 40 newest commits that touched KiCad files, the thread's turn checkpoints, and the project's board and schematic.

## Stacked actions

```
Git.act(cwd, action, message, title, body) -> IO(String)
```

`action` is one of `commit`, `push`, `create_pr`, `commit_push` or `commit_push_pr`. The answer has one line per step. The first failing step ends the chain with `error: <step>: ...`.

- **commit**: runs `git add -A`, then `git commit -m <message>`. The default message is "Update from Backplane". The step answers `commit: <short sha> <subject>`, or `commit: nothing to commit`. Nothing to commit is not a failure, so a later push still runs.
- **push**: runs `git push` when the branch has an upstream. Otherwise it runs `git push -u origin <branch>`. It answers `push: <branch>[ -> origin/<branch>]`. A detached HEAD is an error.
- **create_pr**: runs `gh pr create --title T --body B --head <branch>`, or `--fill` when the title is empty. It answers `pr: <url>`, taken from the last line of gh's output.
