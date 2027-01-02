# The log's commit journal

`native/host/src/journal.rs`, used by `store.rs`. **Off unless asked for** (below). A commit is acknowledged when its lines survive a power cut. Without the
journal that is an fdatasync of `events.jsonl`, which grows at every commit, so each sync also committed ext4's own journal (the new size and extents) and waited behind everybody
else's metadata. Overwriting blocks that were written and synced before needs no such commit.

## The switch

- `<home>/events.jsonl.journal.on`, an empty file: on for that home, whatever starts its hub. Remove it to turn the journal off.
- `BACKPLANE_LOG_JOURNAL=1` in the hub's environment: on. Any other value: off, whatever the file says.

It is read when the hub starts. Off, a commit is what it was before there was a journal. What an earlier run left is put back either way.
Only the hub's own log, on Linux on ext4, where it was measured (`journal::wanted`); elsewhere, and for the mirrors' logs, the switch does nothing.

## How

`<home>/events.jsonl.journal`: 8 MiB, mode 0600. It is made, written and synced once, by a thread behind the commits after the
first 64 of a run: a start writes nothing for it, and until then each commit syncs the log itself. One header block, then a ring of records, each on 4096-byte
blocks of its own.

1. A commit's bytes are appended to `events.jsonl`, unsynced. Every reader of the log sees them there, as before.
2. The same bytes go into the ring as one record (place in the log, sequence, how far the log is synced, a fingerprint of the log just before
   this commit, checksum), and only the ring is fdatasynced. Then the commit is acknowledged.
3. A thread (`log-flush`) fdatasyncs `events.jsonl` at most about 1 s after a commit, sooner when the ring is half full. A record's blocks are used
   again only after that.

The same thread keeps blocks allocated past the end of the log (`fallocate` with `KEEP_SIZE`, 16 MiB, topped up at 8), on the disk before a commit counts on
them. So what the ring holds can be put back on a disk that has filled up since. They do not show in the log's length. A clean stop gives them back; after a
crash they stay until the log grows into them. A failed write that is cut back and an archive cutover lose them, and they are allocated again.

When there are no such blocks, when the ring has no room, or when a commit is over a quarter of it, the log itself is synced, as before. So it is when the ring
fails to write; then the journal is given up until the next start.

## At the start

`Store::open`, journaled or not, looks at the journal first, before the archive's own recovery. From the newest whole record it goes back, one record before
the other, as far as the sync point that one names or until one is missing (overwritten, so the log was synced past it). That run is laid over the log,
the log is synced, the journal removed.

- A torn record is the commit that was being written: never acknowledged, so passed over. Older laps' records are older than the sync point.
- A page that never reached the disk reads as zeros and is filled.
- A log that does not have the fingerprint (restored, another home's, shorter) is not touched. The journal is kept as `events.jsonl.journal.aside`
  (one, the last) and said on stderr. So is one this build cannot read.
- A log in which another program wrote whole lines where the journal has others is not touched either (below, an older build).
- The lines are written and synced again also when the log seems to have them: after a sync that failed they may be in memory alone.

**A disk that does not take the lines** (full, a quota, failing, read-only) does not stop the hub. It starts, reads those lines from the journal into memory, and every
reader sees them in their place (`journal::Hot`). The journal stays as it is, locked, and no new one is made. Commits are refused with the disk's error, as they
are on a full disk without a journal. The write is tried again every second, and before each commit; when it works the journal goes and commits go on, without a
restart. Each line has its own place in the log, so a try that got half way, or a crash in between, changes nothing (`journal::Debt`).

Only a journal or a log that cannot be *read* still stops the start, with the exit code that keeps the guard from going back to an older build: nobody can say
then which commits are missing.

`open_read_only` writes nothing and reads such lines from the journal too.

## Errors while running

- A sync of the log that fails: the kernel may have dropped those pages and says so once. From then on it is as at such a start: the lines are read from
  memory, commits are refused, and they are written again until that works. 64 commits later there is a new journal.
- A commit that neither file took is cut back and refused. Its record may be on the disk, so the journal is removed before anything else is
  written; until that works, commits are refused.
- An archive cutover changes every offset, so the log is synced and the journal emptied, on the disk, before its marker is written.

## Older builds

A clean stop (`restarting::on_exit`) syncs the log and removes the journal: an older build finds the home as it always was.

After a hub that was killed, the log is whole too: the kernel has every byte. An older build leaves the journal file alone, and the next new build finds
that the log already has its records.

After a **power cut or kernel crash**, an older build started before a new one misses the commits since the last sync of the log: normally about the last
second, more (up to the 8 MiB ring) if the log could not be synced, or the disk was too full to put them back. If a new build starts later, it keeps the older build's lines and the journal as
`.journal.aside`: those commits can be read there, and are not put back by themselves. Start the new build once, and stop it, before going back.

A copy of a home made after such a crash needs the journal beside the log. A copy of `events.jsonl` taken from a running machine is whole without it.

## Tests

`native/host/src/journal_tests.rs`: power cuts at every byte of the log and of a record, lost and reordered pages and sectors, many laps, disk errors,
foreign and older journals, archive cutovers. `journal_full_tests.rs`: every step of putting lines back refused with ENOSPC, EIO, EDQUOT and EROFS, after any
number of bytes, with more power cuts and starts in between. Before and after on a real disk:
`BACKPLANE_LOG_JOURNAL=1 BP_JOURNAL_BENCH=<folder on it> cargo test --bin backplane-hub journal_bench -- --ignored --nocapture`.
