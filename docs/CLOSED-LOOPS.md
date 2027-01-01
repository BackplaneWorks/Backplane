# Closed loops

When a message of the person's makes the uberbot start a thread, the person gets exactly one message in that conversation that says how the thread ended:
done, failed, stopped or blocked. It is a reply to what they wrote, and every client shows it as one. The hub sees to it (`native/host/src/bots/mail/loops.rs`);
the prompt only says how.

## When a loop opens

All of these hold:

- The thread is started from the uberbot's own conversation with `thread_launch` (on this machine or another) or `delegate_task`, and not with `report: false`.
- The person started the turn it is started in. The loop belongs to their newest message of that turn.

No loop opens in a turn nobody wrote (a routine, a webhook, mail, a report, a restart's wake), for a thread another bot or thread starts, for a child of a
launched thread, or for a swarm's members. Nothing is guessed: without a message of the person's there is no reference.

The record is the setting `loop.open.<thread>`, written in the same commit as the launch: the person's message and its first words, the conversation, and how
far the closing has come. An empty value is a closed loop. A launch on another machine is recorded under `<link>~<launch>` before it is asked for, and moves to
the thread's id when it has one, so a machine that is away or a restart loses nothing.

## When it stays open

While the thread works, waits for an answer or a usage limit, or watches something. "Launched, here is the link" closes nothing, nor does a status while it
works. A thread that ended and runs again is at work again. A thread the bot sent on (`thread_send`) is at work too; when it has not started after three
minutes, its old end stands. When the bot's back office starts another thread for the same message, the loop goes on with that one.

## How it closes

The thread ended: its turn is over, it failed, it was interrupted or cut by a restart, it was settled, archived or deleted before it finished, it never started
within ten minutes, or its machine no longer has it. Then the first of these closes the loop:

1. **The bot answers in the conversation.** Each turn of the uberbot starts with what it still owes (`<open_loops>`). An ordinary answer that links the thread
   after the bot was shown its end closes the loop, and gets the reference. Nothing follows later.
2. **The back office.** 20 seconds after the end (60 after a failure or a stop, which often goes on by itself) the hub asks the bot in a private turn, one for each
   of the person's messages. The bot sends the thread on, or calls `close_loop {thread, outcome, text}`; with `said` instead of `text` it names a message in
   which it told them already. While the bot is answering the person, the hub waits up to ten minutes.
3. **The hub.** When that turn ended and closed nothing, or said nothing for five minutes, the hub posts a plain closing with the thread's name, how it ended and its
   last words.

The message and the empty record are one commit, so a loop is never closed twice, and after a restart the hub goes on from the records.

## One message for one message

Threads started for the same message that end together are closed in one message. Threads of different messages never share a back-office message: each closing
has one reference, to its own message. Only the bot's own answer in the conversation can close loops of several messages; it then names each of them.

Closings are at least five minutes apart. One that is blocked on the person goes at once. A report of a thread with an open loop makes no card and no back-office turn
of its own, and `tell_person` refuses to say how such a thread ended: the loop says it, once.

## The reference

`reply.msg.<thread>/<message>` is a list of `{id, quote}`. A person's reply carries its reference in its text (`bots/reply.rs`); a bot's has it beside the
message, because an ordinary answer is in the log before the hub knows what it closes. Clients get both the same way: `replyTo {id, quote}` on the entry, and
the rest in `replyAlso` (docs/PHONE-DATA.md). The quote is kept with the loop, so it stays when the person's message is deleted. Linked machines get the
reference with the message. Older messages have none and look as they did.

## Limits

- A thread sent on by the bot after its loop closed opens no new loop, unless the person's message started another thread.
- A launch on another machine that gives no answer and was not queued is an error to the bot, and its loop is dropped.
- When another machine holds the uberbot's conversation by then, the hub that launched posts the plain closing itself.
- Swarms have no loop: a swarm's end is told as before (docs/bots.md).
