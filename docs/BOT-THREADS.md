# A bot's own threads

A bot can start work that belongs to no project. The thread is the bot's: it runs in the bot's folder, shows under the bot in every client's
sidebar, and tells the bot when it ends or asks. And the uberbot hands over what takes long instead of doing it in its own chat.

## Who owns a thread

`ThreadCreated.project` is `bot:<bot id>`, with no `ProjectCreated`, as Quick Chats' is `chats`. A linked machine's is `<link>~bot:<bot id>`. Nothing else
records it: after a restart the log alone says whose thread it is. The words are in `state/botplace.rs`, the rules in `bots/own.rs`.

- **Starting one.** A bot's `thread_launch` or `delegate_task` with no `project`, or with its own name, id or `bot:<id>`, makes one. A thread a bot owns
  starts its threads in the same place. A thread of a project still means its own project.
- **Folder.** `<bots root>/<bot>/threads/<thread>`, made at the start, a repository of its own. The bot's folder is a repository too: its
  `.git/info/exclude` names `/threads/t[-0-9]*/` before the first such folder is made, so git in the bot's chat never takes in or touches a thread's files. A repository that
  took some in before that lets go of them at the next start (out of the index; the files stay), and one made with the chat's own button leaves them out from its first commit.
- **Agent.** It is an ordinary worker: every tool, and a short brief that says whose work it is. It has no bot memory and no cat.
- **Its end and its questions** reach the bot the way those of a project thread the bot launched do (`bots/mail`). When the person's message started it, they are told how it ended (docs/CLOSED-LOOPS.md).
- **Reply, stop, settle, archive, delete, fork** are a thread's own. Deleting the bot deletes its threads.

## A coordinator's chat stays free

The setting `bot.mode.<bot>` is `coordinator` or `worker`. Unset, the uberbot coordinates and any other bot works itself. The desktop sets it in Settings,
Bots, "Long work"; the web in the menu of the bot's chat; the phones in Settings, Bots (`bot.mode`, docs/PHONE-DATA.md). It holds only for the bot's own chat: not for the threads it starts, nor for projects, swarms or routines' threads.

In a coordinator's chat:

1. The agent program starts without its own shell, file-writing, web-search and fetch tools, by that program's own switches (`providers::Denied`).
2. `tools/list` holds only the Backplane tools `own::LIGHT` names. A tool nobody named there is a thread's work, so a new one is refused until someone
   decides. The parts search server is not started for such a chat.
3. A call that comes all the same is refused at the MCP gate (`agents/mcp/gate.rs`). The refusal carries `next.thread_launch`, filled in with the person's
   own message, so one call starts the thread. A permission prompt is judged by the tool it asks for.
4. Backplane cannot know what a person's own MCP servers do or how long they take. They answer three calls a turn, enough for a look-up; the fourth gets
   the same refusal. One slow call among those three can still hold the chat. To be counted, every server of Backplane's list, a remote one too, is
   reached through the hub's wrapper there (`mcpx/gen.rs` `Ctx.coordinates`; elsewhere an agent program connects to most remote ones itself). Codex also
   reads servers from the person's own `config.toml`: they are off in such a chat (`codex_coordinates`). The other agent programs may read a config of their
   own that Backplane neither sees nor counts.

Reading files and threads, messages, memory, reminders, locks and launches stay. A new tool that answers at once belongs in `own::LIGHT`.

## The rows

The hub decides which threads are listed and in what order (`present/botwork.rs`): what asks, what works, what stopped and was not looked at, then the rest by
last activity. Settled, snoozed and archived ones are left out unless they ask. All clients get the same `work` object, the desktop in `bots`, the web and the
phones in `bots.list`, and draw its rows with the painter they have for a project's threads. The fold is the project fold (`sidebar.fold.bot:<id>`), so it is the
same on every device. A folded bot's row says that a thread asks, failed (until it is looked at) or works, in that order. Cats are the bots' alone: a thread's row has a status glyph.
