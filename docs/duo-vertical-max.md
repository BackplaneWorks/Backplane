# iPhone Duo held upright and open: which layout

The open screen upright is about 626 × 890 pt (the planning size; one developer guide gives 669 × 951 for the inner screen, and the rules below hold at both).

**The fold runs across it, not down it.** The cover is 466 × 678 and the open screen is two such halves on its long side, so the hinge crosses the long
side: at the middle of the height upright (y ≈ 445), down the middle on its side (x ≈ 445). [Developer notes for the Duo](https://heynavid.com/duo/developers/) say the
same: "In portrait the fold runs across the inner display." There is no crease at x = 313, so nothing is gained by splitting there.

## What others do

"Confirmed" has a source. "Not confirmed" means no source was found for the upright, open layout; it is not a claim that the app lacks one.

| App | What is known | Upright and open |
|---|---|---|
| Telegram | [Chat list beside the chat on the Duo's inner screen](https://tbreak.com/telegram-iphone-duo-foldable-two-column/) | not confirmed |
| Notion | [Navigation, document and assistant at once when open](https://notioncoach.com/feed/notion-iphone-duo-support); a [review](https://www.geeky-gadgets.com/apple-iphone-duo-productivity-apps/) calls the fixed left panel a waste of width | not confirmed |
| Goodnotes | [Layouts of its own for folded, half folded and open](https://apps.apple.com/us/app/id1444383602) | details not confirmed |
| Slack | [Two columns on iPad, as on the desktop](https://slack.com/intl/en-au/blog/news/ipad-app-new-look-improved-functionality) | not confirmed |
| Apple Mail | iPad upright was [one page with the list slid over it](https://discussions.apple.com/thread/251964889) before iPadOS 26; since then [users report the list stays](https://discussions.apple.com/thread/256138223) | iPad only |
| Discord | Only a [third-party plugin](https://github.com/archside/duo-discord/releases/tag/v0.5.2) was found | not confirmed |
| Shapr3D | [Full modelling on the Duo](https://discourse.shapr3d.com/t/42821), and [panels as islands over a full canvas](https://shapr3d.com/blog/behind-the-shapr3d-user-interface-refresh) | not confirmed |
| Zed | [Agent panel and terminal can dock under the editor](https://zed.dev/docs/reference/all-settings) | a desktop app |
| VS Code | [Panel under the editor by default](https://rune.codes/hub/vscode/how-to-customize-the-vs-code-layout-sidebars-and-panels), and an icon-only activity bar | a desktop app |
| Things 3, Spark | Release notes say only that they are ready for the Duo | not confirmed |
| Linear, Craft, Onshape, Cursor | Nothing useful found | not confirmed |

Platform guidance: Android's [canonical layouts](https://developer.android.com/develop/ui/views/layout/canonical-layouts) keep list and detail side by side for wide windows,
and show one at a time at this width. A [fold guide](https://foldhunt.com/guides/iphone-duo-fold/) describes Zoom upright on the Duo with the shared
screen above the crease and the people below it: the same split as a viewer over its thread.

What carries over: a list beside a conversation is common once two columns fit; tools that need a canvas keep it wide and dock the talk or the terminal under it.

## Options

Widths at 626, heights at 832 (890 less the bars).

### Reading and writing, no viewer

| Option | List | Thread | Verdict |
|---|---|---|---|
| **Sidebar + thread** | 232 | 394 | **Default.** Every thread's name stays in view, and the thread is as wide as a phone's |
| **Rail + thread** | 52 | 574 | **One press away**, and kept. For long replies, tables and code |
| Halves | 313 | 313 | No. The thread is narrower than a phone's, and the split is not on the fold |

The experimental home overview uses 260 and 366 pt at this width, or 266 and 360 at accessibility text sizes. At 890 pt it uses 320 and 570 pt. Back from the first selection returns to the overview. Opening a viewer restores the usual three-column or stacked layout.

### With a viewer

| Option | Viewer | Thread | Verdict |
|---|---|---|---|
| **Rail, viewer over thread** | 574 × 421 | 574 × 411 | **Default.** The split is on the fold, and the composer stays under the thumbs |
| Viewer over thread, no rail | 626 × 421 | 626 × 411 | 9% more viewer, but every switch of thread needs the drawer first |
| Sidebar, viewer over thread | 394 × 421 | 394 × 411 | No. A board loses a third of its width to a list |
| Viewer beside thread | 313 × 832 | 313 × 832 | No. A landscape board or sheet is fitted to 313 pt |
| Viewer over everything | 626 × 832 | none | No. The agent's work and its thread are not seen together |

For a board twice as wide as it is high, fitted to the pane: 574 × 287 pt stacked against 313 × 157 beside the thread, 3.4 times the area.

## What it does

- **No viewer:** the sidebar and the thread. The sidebar's button puts it away to the rail, and the choice is kept.
- **With a viewer:** the rail, the viewer on the upper half, the thread and composer on the lower. The rail's top button slides the full sidebar over them.
- **The edge between them** has a grip. It rests on the fold, low (35%, for reading) or high (as far as the thread's 300 pt allow). A double tap returns
  it to the fold. While it is dragged only a line moves, and the parts take their new size once.
- **The keyboard** takes height from the viewer first. The thread keeps 300 pt.
- **Half folded:** nothing lies in the hinge's strip, the grip is off, and the viewer keeps to the upper half.
- **Turned or folded:** the open page, its scroll position and its draft stay, because the thread is the same view in every shape.

## The composer and the head: height goes to the conversation

`ComposerShape.swift` has the rule and its test. Memory, context and usage never have a row: they are in the + menu (`ctx`, the memory's words) and in the Usage & Models sheet it opens.

| When | Composer | Height |
|---|---|---|
| The keyboard is up, a short screen, or 560 pt of width | +, the model, the field, the mic or Send in one row | 45 |
| A tall phone at rest | the field, and under it +, the model by name, the mic and Send | 93 |

- The model is a chip with its name from 560 pt, its maker's mark from 376 (the folded Duo has 382 beside its camera), and a line of the + menu below that. A tap opens the picker; held, it shows the favorite models, and the same finger slides onto one (docs/PHONE-DATA.md, Favorites).
- The context colours the composer's top line at rest, which takes no height. While typing or on a short screen it is not drawn.
- Buttons are drawn 40 pt high and pressed at 44: the row's padding and the gaps are the rest.
- **On its side** the system keeps a navigation bar's buttons in the strip with the clock, at no height. A thread that reaches that strip uses the system's bar;
  when the bar takes a row at the top all the same, the thread draws its own 44 pt head. While typing on a screen held on its side there is no head.
- **The corner with the camera and the clock** is one surface with the title row and the column of buttons, in the panel colour, with one line along the page
  (`BarGround`). The page's own ground ends at that line. No page sets a bar background of its own: at the side the system draws it as a strip across the column.
- **A chat's buttons at the side** (`ThreadBar`), from the top, always in this order: Viewer, Find, New, Focus, Terminal, Buy, Stop. Each is there only where it
  does something the page does not show already:

  | Page | Folded | Open, with the list or its rail beside it |
  |---|---|---|
  | The uberbot's chat | Viewer, Find, New, Focus | Viewer, Find, Terminal |
  | A project's thread | Viewer, Find, New thread, Terminal | Viewer, Find, Terminal |
  | Another bot's chat | Viewer, Find, Terminal | Viewer, Find, Terminal |
  | A room, a swarm | Terminal | Terminal |
  | Home | New, Search, the uberbot, Settings | (the list has them) |

  Buy comes when the hub offers it, Stop when the agent works and something is typed (until then the composer's button is Stop). What does not fit, as with the
  keyboard up, the system moves into its "…" menu, with the thread's other actions.
- While typing or on a short screen, Latest floats over the last rows.
