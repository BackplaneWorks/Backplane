# Links: one grammar for every client

A link in a message is resolved by the hub, so it opens the same thing in the desktop, the web app and both phones, whichever machine wrote it.

## What an agent writes
Agents read this in their prompt (`LINKS`, `native/host/src/agents/prompt.rs`). Always `[words](target)`; never a bare id as prose.

| To link | Target |
| --- | --- |
| a thread | `backplane://thread/<id>`, `#<message id>` after it for a message |
| a thread of another machine | `backplane://thread/<machine>~<id>` (its link id or its name) |
| a project, a room or swarm, a bot | `backplane://project/<id>`, `backplane://room/<id>`, `backplane://bot/<id>` |
| a page of Settings | `backplane://settings/<page>` |
| a file | its absolute path (`/home/user/a.rs`, `C:\work\a.rs`, `file:///…`), `:12`, `#L12` or `#L12-L20` for lines |
| a file of another project or machine | `backplane://file/<project or thread id>/<path from its root>#L12` |
| a commit, pull request or issue | its https address; `#123` and `owner/repo#123` link by themselves in a project whose origin is on GitHub |
| mail | the plain address, `mailto:person@example.com?subject=…` (`subject`, `body`, `cc`, `bcc` only), or the message's https address |
| the web | `https://…` |

`md/refs.rs` parses and writes the `backplane://` form; a bare id (`t1700000000-1`, `<link>~t1700000000-1`) is read as the same reference.

## What the person reads
A reference to a thread, project, room or bot is a pill with its name, never its id: `%Project · Title`, `%Project`, `#Room`, `@Bot`. The author's
own words stay, under the project's name. A reference the hub cannot find says so ("Unknown thread", "Thread on another machine"). The hub names it
(`native/host/src/present/reflabel.rs`), from its own log and the linked machines' mirrors:
- the desktop, room and swarm pages get it in the rendered nodes (`pill`, `title`, `project`, `state` on the anchor, its text replaced);
- the web app and the phones draw the Markdown themselves and get `links` beside the text (docs/PHONE-DATA.md).

A renamed thread is renamed in every message that names it the next time the message is drawn.

## Opening
- Desktop: `screens/linkroute.rs` sorts a press into the browser, `link-open` or `link-file`; the hub decides the rest (`present/linkopen.rs`,
  `present/filelink.rs`).
- Web and phones: `link.resolve` (`data/link.rs`) answers what to show.
- A path in a message of a linked machine is that machine's: the hub asks it (`files.resolve`, a signed request) and the file is read through the
  thread there. It never falls back to a file of the same name here.

## `link_open`: an agent opens a link now
`link_open {url}` (`native/host/src/files/openlink.rs`) opens one link for the person as if they had pressed it.
- Allowed: http(s) without a user name in the address, `mailto:` or a plain address, the `backplane://` links above, and files Backplane's own
  viewers draw. Every other scheme is refused, and a file is never handed to the system's app.
- One window opens it: the one in use that shows the thread, else the one used last. With nobody at a window it answers `opened: false` and the
  agent puts the link in its reply. Phones are not opened.
- When the thread is on show at another of the owner's machines, that machine opens it (`link.open`, a signed request; it checks the link again).
- Five a minute for each thread. An organization's web rules apply to web addresses.
- The window gets `{t:"link.open", thread, url}`. A browser may hold back a page's pop-up; the web app then shows the link to press.
