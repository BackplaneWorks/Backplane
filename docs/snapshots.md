# Snapshots before agent turns (#1163)

A review request on a KiCad project that had been copied into a plain folder removed about 90% of the board, and nothing could bring it
back: the per-turn checkpoints (`agents/hist.rs`) skip a folder that is not a git repository. Now the hub, never the agent, guarantees a
way back.

## Every project is a git repository

`files/snapshot.rs` `ensure_repo`, at `project.add`/`project.new` (in the background) and at every turn's start (before the agent gets
its input):

- A folder in no repository: `git init`, git config `backplane.created=true`, `/.backplane/` in `.git/info/exclude`, the default
  `.gitignore` (KiCad's backups, `_autosave-*`, `#auto_saved_files#`, lock files, `fp-info-cache`, `*.kicad_prl`, `.history/`,
  build outputs) appended to the folder's own if it has one (never rewritten), then a first commit of everything there:
  "Backplane: snapshot of existing work before first use".
- A file over 50 MB is left out and named in the thread's line ("Left out, over 50 MB each: ..."), never silently.
- A home folder, the filesystem root, or more than 50,000 files is not made a repository, and the thread says so.
- A folder already inside a repository is left as it is.

The hub's commits are made as `Backplane <backplane@localhost>` with hooks and the repository's filters off (`files/git.rs` `SAFE`), so a
computer where git was never told a name still gets its snapshots. Nothing is stashed, reset or discarded.

## A snapshot before every turn and before its first write

`agents/snapguard.rs` `turn_guard_start` runs at all four places a turn starts (after `settle_ends`, before the agent's input). It takes
the work tree (tracked, untracked, not ignored, not huge) as a commit named `refs/backplane/snapshots/<thread>/<n>` with the
subject "Backplane: snapshot before <thread> turn <n>" (the thread's title in the body):

- In a repository Backplane made, the commit is on the checked-out branch.
- With Settings > Projects and git > Keep Backplane's commits off my branch on (`git.off_branch`, off by default; #1188, docs/git.md), it is on its ref there too, and such a repository's first commit is `refs/backplane/first`, its branch left unborn: no snapshot or restore then writes any branch.
- In a repository the person already had, it is a commit of its own whose parent is HEAD. Their branch, index, staged changes and stash
  are untouched (the KiCad lead's condition: such repositories carry hooks, landing rules and other threads' half-done work).
- When nothing changed, the ref names HEAD.

The turn's first write through the hub (`kicad_edit`, a `kicad_ipc` write, `files_write`/`mkdir`/`rename`/`delete`) snapshots again
(`<n>-edit`) before the write, before the document's gate and any save. A snapshot reads only what is on disk. It never triggers a save
or takes a document's lock. The design files the turn changed are still committed to main at its end by `agents/design.rs`
(`design_record`). Snapshots, restores and those design commits take one lock per repository (`snapshot::repo_lock`).

Git missing: the turn does not start. It fails with what to do, and the thread gets an Install Git ask (setup's own install,
`settings/tools_install.rs`).

## A review is read-only

Only a plain review starts review mode (`files/reviewask.rs`, #1305): a SHORT request (one paragraph, at most 280 characters) that
LEADS with a review ask ("review the board", "audit the schematic", "check over the layout", "what's left?", "summarize...") and asks
for no change or new work (no fix, add, route, design, make, write, export, fab files...; "make a task list" or "write a summary" is
the review's own answer). A design brief that also asks for "a summary with renders" or a stock check is work, and a status question
is no review. The rule fails open: what it cannot place is not a review. The setting `review.ro.<thread>` holds it ("1"); it lasts
through follow-ups until a message asks for a change (that list, or "go ahead", "keep going", "yes").
The thread shows it: a bar over the message box ("Read-only: this request looked like a review...") and "Read-only" by the thread's
name. The bar's Allow edits sends `thread.review {thread, on: false}`: review mode goes off at once, the running turn's guard too (its
next write goes through), the hub logs it and tells the agent (a running Claude turn at once, through the ride). The setting is then "0"
and the bar offers Read-only again (`on: true`) until the person's next message, which decides afresh. A review's message tells the
agent it is read-only and how the person lifts it.
In review mode:

- The hub refuses writes to design files from `kicad_edit`, `kicad_ipc` (reads, `OpenDocument`, layers, selection, checks and exports
  go on: `snapguard::review_allows`) and the `files_*` tools. Each refusal says why and how the person asks for the change. The
  review's own `.backplane/review.md` is no design file.
- Claude is started with deny rules for the design files' Edit/Write and for `rm`, `mv` and the git commands that discard work
  (`snapguard::CLAUDE_DENY`). Deny rules hold in every permission mode, and a change of mode restarts Claude.
- At the turn's end, any design file a review changed (whatever tool it used) opens the restore ask.

## Mass deletions

- KiCad IPC writes (`kicad_write_guard`) never refuse or block on approval for large deletions (including schematic redraws, full PCB
  rip-ups, and bot-launched or auto-restarted turns). Instead, Backplane ensures git snapshot commits exist before the turn, before the
  first write (`<n>-edit`), before subsequent `DeleteItems` calls (`<n>-pre-delete`), and on every `SaveDocument` (`commit_design`), so
  rollback is always one git commit away.
- At the turn's end, `turn_guard_end` compares every board and schematic in the snapshot with the disk (`count_items`: footprints,
  tracks, vias, zones, drawings; placed symbols, wires, labels...). A loss past a fifth of the document's items (and at least 10), or a
  document deleted, opens the non-blocking restore ask, whatever tool did it.

## Restore to before a turn

- The restore ask (kind input, tool `snapshot_restore`): **Restore to before this turn** or **Keep this turn's changes**. It shows on
  every client, as asks do, and the next turn closes it as kept.
- `/restore` (the thread's last turn) or `/restore <n>` sent as a message. The hub restores, no agent turn starts.
- `/restore revert-<n>` (or `/restore revert` for the last one) puts the project back as it was before one of the thread's reverts, see below.
- **Restore to before this** on the person's message (hover on the desktop, long-press on the phones). The hub puts `restore: {turn, commit, info}`
  on the message that started the turn (`present::thread::restore_points`: each snapshot line goes to the newest message of the person's since
  the snapshot before it). The confirm shows `info` (`Turn 12 · 0bac077 · on its own ref; your branch is untouched`), and Restore sends
  `thread.restore {thread, turn, commit}`. `turn` 0 comes from a line logged before lines named their turn; the hub then finds the snapshot by `commit`.

## Quiet bookkeeping (no timeline rows)

Every turn's snapshot is logged as a `git` activity: `Snapshot before turn <n>: <commit> (<where>)...` or
`Nothing uncommitted before turn <n>: ...`. These rows are quiet. So are "The snapshot of this project is taking more than N s" (a large folder), a folder made a repository and a turn end's `Committed/Recorded N design files`
(`present::thread::quiet_act`). Quiet rows stay in the log, `thread_read` gives them to agents, and Compare in the design history lists the
snapshots (`refs.sh` `snap`: "Before turn N"). The desktop and the phones draw no row for them (`present::thread::Noise`, the same rule in
`fold_shown` and data/1's `thread.entries` and pushes). A warning or an error always shows (a commit line that says its push failed is not
quiet). The one exception: a warning that repeats the last warning of its kind word for word, with nothing else of that kind between, shows
once. A failing commit warns at the first turn, not at every turn.

`snapshot::restore` first snapshots the current state (`<n>-before-restore`). It then writes every file of the snapshot, removes the
files that were added since (ignored files are in neither snapshot, so they are never touched), and snapshots the result
(`<n>-restored`). That last snapshot is a new commit on the branch in Backplane's own repository, and on the ref otherwise. Nothing is
lost either way. A running turn is not restored under.

A restore is done whole or not at all (`files/swap.rs`). The files it needs are first written to `<git dir>/backplane-undo`. Then the old
ones are moved there and the new ones moved in, and at the first step that fails every step is taken back. If a file cannot be moved back,
the message names it and the snapshot that has it. On a disk that ignores case, a file whose name changed only
in case comes back under the snapshot's name (a folder may keep its present spelling).

A file that goes through a filter in the repository's own git config is left alone while it is the same in both snapshots. The hub does not run
such filters, so a snapshot has either the file as it was on disk (the hub stored it) or the text the filter made of it (the person's git stored
it). Only the first can be put back, and the tree does not tell which it is. So in such a repository the last line of the message says it:
`Backplane-Filtered-Files-Held-As-On-Disk: [["<path>","<blob id>"],...]`, with every filtered file whose bytes on disk were those of its blob when
the snapshot was taken (or `"too many"`, over 300). When the snapshot is a commit of the branch, the ref names a commit of its own on top of
it with this line and the same tree; the branch never gets the line. A changed file with a filter is restored when the snapshot lists it with that
blob and the file as it is now is held the same way. Otherwise nothing is restored, and the message names the file and says why. A snapshot from
before this line existed is refused in the same way when such a file changed.

Each step is written down in `<git dir>/backplane-undo` before it is done. When Backplane is killed on the way, the next start says so once in
the thread and does nothing else. That holds for the main checkout and for a thread's own worktree; when the restore's
thread does not work in that folder, a thread that does is told. `/restore` alone then only puts the files back as they were before the cut restore; `/restore <turn>` and the
Restore button do that first and go on. When it cannot be seen whether there is a cut one (another Backplane is at
work there, its record cannot be read, or git cannot open the thread's worktree), `/restore` alone restores nothing and says so. When one of those files was changed since, nothing is touched: the message names it
and the folder with the old files, and the next try goes on without them. After a power cut the last steps may be missing from that record.

When a thread's own worktree has lost its `.git`, git takes the folder for a part of the main checkout. Revert, Discard, Stage, Commit, Push and
`/restore` are then refused and name the folder and the command that mends it, `git -C '<project>' worktree repair`.

"Revert to turn" puts a turn's checkpoint back by the same steps and the same rule; the checkpoint's own message has the line. After a cut
restore or revert it puts the files back first, too. It writes only what
differs and has no limit of 50 MB. A file a sparse checkout leaves out is written or removed too when it differs, unless it was changed on disk:
then nothing is reverted, and the message names it. The same when something else is in the place of a submodule left out, unless the turn has
nothing there: then it stays.

A revert can take away what nobody else has: a file made or edited after the turn is in no checkpoint and in no commit. So before the first
file changes, the state is kept as `refs/backplane/snapshots/<thread>/revert-<n>`, each revert under its own number, and the note in the thread
says how many files that is and which command brings them back. When the ref cannot be written, or a file is saved while the revert is under way, nothing is reverted. When everything that changes is in HEAD,
and git would write it out byte for byte as it is on disk, there is no ref and no note. The commit has the whole state; its parent has the changed files byte for byte, because
git's own tree may hold another text (mixed line ends, `$Id$`), and `/restore revert-<n>` writes those. A file neither the revert nor anybody since
changed is left alone. It works in the folder the revert changed: for a hardware project's thread its own worktree, while `/restore <n>` puts back the
main checkout. When the thread has another folder now, or that worktree is gone, it writes nothing and says which ref has the files. A worktree
only moved is the same one, once the thread has its new path. The ref stays, like the
thread's other restore points: the hub deletes none of them. Files over 50 MB are kept too, but `/restore` does not write over one that is there: `git cat-file blob <ref>^:<file>` has it. An ignored file is neither
kept nor touched, but for one in the way of a file the turn had, of which git already has the text: that one is replaced, and kept with its own bytes.

A file over 50 MB is in no snapshot as it is on disk, so a restore never replaces or removes one. It is named: `Left as they are, over 50 MB
each: ...`. The rest is restored.

## Setup: Git

On a Windows with no Git yet, adding, making and listing project folders run in Rust (their scripts need Git's sh), so the first
project and its Install Git ask are reachable. The ask closes at the next turn once git runs. The hub's own asks alert with their text,
never their tool id.

Design tools has a Git row: its version, or Install.

- Windows: winget `Git.Git`. Without winget, Git for Windows' pinned installer (`GIT_WIN`: version, address, size and sha256) is
  downloaded and run silently: for this user into `%LOCALAPPDATA%\Programs\Git` from a hub that is not elevated, for all users into
  Program Files from an elevated one (its installer ignores `/CURRENTUSER`). It is never run over a Git installed for all users: the
  press says where that Git is and to update it there (on bp-win, running it over one moved the machine's Git into one user's folder).
- macOS: Homebrew's git, else `xcode-select --install`.
- Linux: the distribution's package through `pkexec` when a desktop can ask for the password, else the command to copy.

Git older than 2.31 counts as missing. Afterwards the hub finds it without a restart. On Windows `tools_install::git_pick_up` puts
Git's `cmd` folder on the hub's PATH, and the shell lookup tries again after a miss. Snapshots need no `user.name`/`user.email`; they
are Backplane's own.

Tests: `agents/tests/snapguard.rs` (#1163's scenario, an existing repository with uncommitted work, an edit then `/restore`, large
deletions succeeding with pre-edit/post-save git commits), `files/snapshot.rs` and `agents/snapguard.rs` units, `present/onboard.rs`
and `settings/tools_install.rs` for
setup.
