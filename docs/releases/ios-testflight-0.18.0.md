<!--
"What to Test" for the first 0.18.0 build on TestFlight. Put on a build with scripts/mobile/asc_notes.py, which leaves this comment out.
Before it is sent, take out every line whose change is not in the uploaded commit:
  Home                     the new Home is on in a Release build (DataThreadsView.design), not only behind BACKPLANE_HOME
  Boards and 3D            the viewer modes and the STEP that sharpens in place are merged
  Duo, buttons at the side the duo-side-bar work is merged
  Open at the newest       fix/ios-threads-open-at-newest is merged
  Keyboard                 fix/ios-keyboard-composer-room is merged
-->
# Backplane 0.18.0, first test build

This is not the public release.

The app has a new look. Every screen was touched, so please use it as you do every day and tell us where it gets in your way.

## Please try

- **Home.** What needs you comes first, then what is running. Answer a request, stop an agent and start a thread from there. Is anything you used before hard to find?
- **New on Home: hold for more.** One press on + starts a thread in your first project. Hold + for New project and New chat. Hold a thread's row for its project. To change the order of Home's lists, hold the Focus, Projects, Crew switch.
- **Swarms.** To remove a member, open the members sheet, then swipe the member.
- **Chat with the keyboard up.** The conversation should keep most of the space above the keyboard, and the title, the message box and Send should all stay in sight. Try a long draft and a large text size.
- **The line over the message box.** Queued messages, background work, the plan and requests are now one line. Tap it to see everything.
- **Opening a thread.** It should always open at its newest message, also while the agent is writing.
- **Model picker.** Turn the wheel to an agent, then pick a model. Nothing changes until you press Set. Starring a model must not switch to it.
- **Boards, schematics and 3D.** Move, select and draw on a board with the viewer's modes. Open a STEP file: it should show roughly at once, then sharpen.
- **Settings.** Search for a setting by name.

## On an iPhone Duo

- Fold and unfold in the middle of a chat, with the keyboard up and with a draft in the box. Nothing should be lost, cut off or covered.
- Turn it upright and sideways. The buttons at the side should stay clear of the camera corner.

## Also worth a look

- Light and dark, and the largest text sizes. Dark now uses the desktop's Workbench colours.
- Japanese and Spanish: words that are cut off or still in English.

## Known, no need to report

- At the largest text size on a folded iPhone Duo, the conversation has too little room while you type: 44.7% of the space above the keyboard with one typed line, 28.1% while an agent asks for a secret, where the letters also touch the edge of the field. It will be repaired before the public 0.18.0.
- There too, with a secret request open, the message field is cramped and overlaps the box. The full-screen button shows the whole draft.
- A long draft opened over the whole screen needs a tap before the keyboard comes.
- Tapping a button in the list of background work while the agent writes may do nothing. Tap it again.
- Cancel closes the box for a secret, but the agent's request stays open.

## When something is wrong

Take a screenshot and choose Share, then Share Beta Feedback. Say which iPhone it is, whether a Duo was folded or open, and what you did just before.
