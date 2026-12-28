# Infinite context for bots

With its flag on, every bot's thread keeps one conversation that never ends, after UniiChat
(github.com/VictorTaelin/uniichat, `Memory.ts`). The code is
`native/host/src/bots/recall/` (`tree.rs` is the pure part) and the seam
`native/host/src/agents/recall.rs`.

- **The tree.** A leaf holds a message from the person or a report
  (`user`), a bot reply (`you`), or a Backplane note (`note`). Routine
  idle notices still wake the swarm starter. They and private restart
  checks stay out of new history. A push card during a check keeps its
  own line. A direct question or notification makes the wake visible.
  Leaf (0, i) is message i. Node (l, i) merges (l-1, 2i) and (l-1, 2i+1).
  Leaves use up to 512 bytes and merged lines up to 768.
- **Kept in the log.** A compactor call writes a `RecallNotedV2` event.
  A batch merge saves the view in `RecallViewV2`. Both fold into the
  bots checkpoint. During a cold rebuild, the fold preserves the old
  numbering through the last legacy summary event so existing links
  keep pointing to the same messages.
- **The view.** Recent messages have individual lines. Older lines cover
  broader spans. The view grows by appending lines until it exceeds
  48,000 bytes. Then a batch merges adjacent pairs, aiming for 32,000
  bytes for histories of at least 512 messages and 24,000 for shorter
  ones. The hub keeps a merged view only if it fits. While summaries
  are missing, a fixed notice takes the place of omitted older lines.
- **Turns.** A fresh provider session starts with the view in `<chat>`.
  Paired machines, tasks, standing rules, `<memory>` and the new message
  follow it. Ordinary sessions keep machines and tasks in their system
  prompt. Messages sent into a running turn stay in that session.
- **Search and zoom.** `memory_search` requires every term. Quotes group
  a phrase. Exact phrases rank first, then matches within 400 characters,
  then scattered terms, newest first in each group. An underscore is
  part of an identifier. `memory_zoom(id, n)` opens a line into its two
  halves. With n = 1 it reads the original message, including sender
  and timestamp.
- **Durable memory.** Unpinned facts and preferences leave automatic
  recall after 90 days, notes after 30 days. `include_archived: true`
  retrieves them with `memory_recall` or `memory_list`. Saving the key
  again refreshes its age. User records and pins remain active.
  The coordinator keeps the newest 32 private assessments. A turn
  includes up to 3,500 characters of assessment history, with up to
  700 characters of body per record.
- **The compactor.** Settings `recall.provider` and `recall.model` select
  the writer (Haiku on Claude by default). A call batches up to eight
  independent nodes across levels. Small batches wait for four ready
  nodes or a closing message at least 150 seconds old. The default
  concurrency is two calls (`recall.jobs`). A failed call holds a thread
  for a minute, doubling to half an hour. Three invalid answers defer
  a missing node for five minutes. If an optional upgrade fails validation
  three times, the hub keeps the usable extract until the next restart.
  Two consecutive empty answers or timeouts
  hold a Claude login for three minutes. Once caught up, the writer
  can replace visible historical extracts with model summaries.
  Nothing runs on a copy of a log or in safe mode.
- **Switches.** Off by default: Settings > Agents, "Bots: infinite
  context (beta)" (`recall.bots` = on). While it is off nothing runs: no
  thread has it, the compactor writes nothing, memory_zoom is not listed.
  With it on, every bot has it unless its Settings tab turns it off
  (`recall.bot.<id>` = off), and `recall.thread.<id>` = on gives any
  other long-lived thread the same.
- **Progress.** `progress.rs` measures a thread's tree after each compactor
  call and each round (only when its messages, lines, kept view or hold
  moved): the tree's lines that have their line, of all 2n - (roots) of
  them; the messages whose own line is not written (behind); the view's
  bytes as the next turn would read it, against 48 KB; and a hold's retry
  time. Its words are the hub's (`memory: 92% written · view 32/48 KB`,
  `caught up`, `12 messages behind`, `held: retry at 14:05`) and every
  client draws them: the bot's Settings tab (two bars: lines, view), the
  thread's context chip on the desktop (a small bar and the words instead
  of the session's context), and over the composer on the phones and the
  web (data/1 `thread.memory`, null for a thread without infinite
  context). A change is pushed with no log line: a `memory` frame re-sends
  the thread's row to the phones and the web, and the desktop's views are
  drawn again.
