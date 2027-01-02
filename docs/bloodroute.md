# Bloodroute (Settings → Labs)

[Bloodroute](https://github.com/XZCendence/bloodroute) is a PCB autorouter by XZCendence, written in the Blood language. It reads a
KiCad board with its net classes and design rules, routes the whole board, and writes a new board file. In Backplane it is an experiment:
a second router that agents can use as the tool `bloodroute` once the person turns on **Settings → Labs → Bloodroute**
(`labs.bloodroute`, off by default). Backplane's own router, `kicad_edit {route: ...}`, stays the default and does not change.

Off, agents see no such tool, `harness_guide` does not mention it, a call is answered as an unknown tool, and nothing is downloaded
(`off_changes_nothing` in `native/host/src/agents/tests/bloodroute.rs`).

## Licence

The repository has no licence file, so nobody but its author may redistribute it. Backplane's releases therefore contain neither its source
nor a program built from it. Turning the switch on fetches the source from GitHub to that computer and builds it there. Shipping it in a
release needs XZCendence's permission first.

## Setup

Backplane builds one exact commit of its fork, [BackplaneWorks/bloodroute](https://github.com/BackplaneWorks/bloodroute), named by
`COMMIT` in `native/host/src/kicad/bloodroute.rs`. The fork's history is the original's, plus one commit of ours: a run whose preparation
outlasts its time limit stopped with an integer overflow.

The hub checks for Clang, fetches the commit, downloads the official Blood compiler (MIT, about 140 MB) and compares its SHA-256,
builds with an empty environment, starts the program once, and deletes the compiler. The result is one program of about 3 MB in
`<home>/bloodroute/<commit>-<compiler>/`. The Labs row shows each step and, when one fails, why.

| Platform | Switch | Needs |
|---|---|---|
| Linux x86_64 | available | Clang 16 or newer |
| Linux arm64 | available, not tried yet | Clang 18 or newer |
| Mac with Apple silicon | available, not tried yet | Xcode's command line tools, Clang 17 or newer |
| Windows, Intel Mac | greyed out, and says so | |

To move the pin: read every change between the two commits (build files and anything that opens files, runs programs or uses the network),
run the fork's own tests, route the boards below again, then set `COMMIT`. A hub with the switch on builds the new one at its next start.

## What a call does

1. It refuses a board with unsaved changes, or one the person is working on, and takes the document's lock.
2. It copies the board, project and custom rules to the hub's cache and runs the program there with an empty environment. One run at a
   time. Stopping the turn ends the program; one that overruns its time by half and a minute is stopped.
3. It compares the two files. Anything but tracks, vias and clearings for pours having changed, or a locked item gone, refuses the result.
4. KiCad's DRC checks both copies with the pours filled. More errors of any kind, or more unconnected items, refuses the result.
   Bloodroute's own count of open connections is not used: it can call a net complete that KiCad does not.
5. If the board on disk is still the one it read, the change goes in as one `kicad_edit` commit.

Without `ripup` every track and via on the board stays, and only open connections are routed. With `ripup: true` the unlocked copper of the
chosen nets is replaced; boards with length-tuning patterns refuse that.

It makes through vias only, moves no parts, and follows only some custom rules (`.kicad_dru`). `time_s` is a target: a step under way is
finished first.

## Measured

2 January 2027, on three demo boards that come with KiCad, with every track and via taken off. Linux x86_64, KiCad 10.99.0-bp.17.4, on a PC
busy with other work, so the times are rough. Bloodroute ran at `3732799a59` with the tool's own defaults and a 60 s target, each board
twice; Backplane's router had one `route` op over every net with two or more pads and its longest budget, 300 s, but where the table says 150. "Open" and the errors are
KiCad's DRC with the pours filled, and "new errors" are those the board without tracks did not have.

| Board | Router | Time | Open | New errors | Vias | Length |
|---|---|---|---|---|---|---|
| pic_programmer | Bloodroute | 6.4 s, 6.4 s | 1, 1 of 86 | none | 8, 8 | 1426, 1426 mm |
| | Backplane | 126.7 s | 4 of 86 | 27: 10 via_diameter, 10 drill_out_of_range, 5 clearance, 2 shorting_items | 10 | 1659 mm |
| StickHub | Bloodroute | 14.6 s, 11.0 s | 0, 0 of 128 | none | 51, 47 | 464, 458 mm |
| | Backplane | 73.8 s | 57 of 128 | none | 13 | 199 mm |
| RoyalBlue54L-Feather | Bloodroute | 63.4 s, 61.1 s | 7, 10 of 146 | none | 137, 138 | 1282, 1275 mm |
| | Backplane, 150 s budget | 151.2 s | 134 of 146 | none | 3 | 99 mm |

With a 300 s budget Backplane's router gave no result on RoyalBlue54L-Feather: `kicad_edit` ends a call after 210 s, and nothing was saved.

This compares routing a whole board from nothing, which is not what agents mostly use Backplane's router for: it routes the nets it is asked
for, one after the other, with a few tries in another order, and [kicad-route-bench.md](kicad-route-bench.md) has its results on that. A
shorter length beside more open connections is only less board routed.

Where Bloodroute falls short:

- On pic_programmer it reports every connection made, and KiCad finds one of VCC open. That is why the tool goes by KiCad's count.
- On RoyalBlue54L-Feather 7 to 10 connections stay open at 60 s, and two runs of the same board do not end the same.
- `time_s` is not kept exactly. With 2 s on StickHub a run took 36 s, and one with 30 s was still going at 75 s.
