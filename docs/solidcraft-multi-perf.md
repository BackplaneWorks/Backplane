# SolidCraft multi-instance benchmark

The script starts a private Linux display with Xvfb and i3. Install python-xlib, psutil and Pillow. For the web run also install Python Playwright and Google Chrome. Set `SOLIDCRAFT_BIN_DIR` to the directory containing both 0.80.0 executables, and `BACKPLANE_SOLIDCRAFT_WEB` to the unpacked 0.80.0 web bundle. These are the pinned releases from the hub's SolidCraft runtime and web modules.

Build both binaries with the same profile. The original measurements compare `4b5530a8a8` with the same checkout plus the initial patch (“Reduce per-pane SolidCraft discovery and isolate project monitors”). The orbit follow-up below uses a more recent baseline. Keep a copy of each baseline binary in scratch space before rebuilding. Run the same script with each pair. Run one measurement at a time. The output directory holds temporary hub credentials and should be deleted after collecting the JSONL files.

```sh
. scripts/lib-bptmp.sh
(cd native/host && ../../scripts/cargo-q build --offline --profile fast --bin backplane-hub)
(cd native/gpui && ../../scripts/cargo-q build --offline --profile fast --bin backplane-gpui)
hub=native/host/target/fast/backplane-hub
client=native/gpui/target/fast/backplane-gpui
out=$(mktemp -d)
python3 test/e2e/solidcraft-multi-perf.py "$hub" "$client" "$out/native" > "$out/native.jsonl"
python3 test/e2e/solidcraft-multi-perf.py "$hub" "$client" "$out/web" --web > "$out/web.jsonl"
```

## What the numbers mean

- One local hub, distinct projects, one GPUI client per project, and a parametric box with a cut per design. Each new client opens while the others stay alive. The open timer runs from the scripted mark before view selection to a painted, ready child. For background runs the test unmaps the other X11 containers while keeping their controls live.
- The default 60 extra unmapped root windows model a busy desktop. Use `--windows 0` to remove them. X RECORD counts QueryTree and GetProperty on the pane connections in a separate three-second interval. These include normal focus and frame queries. Voluntary context switches count main-thread waits from all causes.
- XTest injects Shift+middle drag, middle drag and wheel input. FPS counts distinct images of a 240 by 200 pixel viewport patch during each two-second gesture. First change measures the time from gesture start through X server readback. Neither metric measures physical monitor scanout.
- CPU is summed across processes of each kind, with one core at 100%. RSS includes shared mappings. The optional NVIDIA reading is a single per-process sample near the end of each interval. A dash means unavailable. GPUI uses lavapipe on Xvfb. SolidCraft chooses its own renderer.
- Each MCP sample starts one HTTP request per project concurrently, three rounds per tool. The script checks for tool errors, exports STEP and reads back each saved design's format and width. Wall time includes serialization and IPC. It does not isolate mutex wait time.
- Chrome uses the real authenticated hub shell in same-origin iframes. The test requests WebGL2 with SwiftShader available. Engine time ends at TrunkApplicationStarted. Ready includes design staging, startup and opening. Resource Timing reports decoded bytes even for browser cache hits. Each frame gets a separate linear memory and saves a distinct width, checked on disk.

## Initial measurements before the orbit follow-up

One sequential run of each binary per configuration on a shared 32-thread Linux workstation with an RTX 5080. Each native child had a 739 by 757 viewport. The first number is the baseline, the second is the branch. The [raw records](solidcraft-multi-perf.jsonl) include per-gesture CPU, RSS, GPU samples and each individual MCP request.

### Desktop discovery

Each pane was walking the desktop on the main thread every 60 ms after attachment, asking for window properties synchronously, with duplicate dialog and parked-window searches. The initial patch batched discovery by level, used root-window notifications for changes and reconciled once a second. Direct frame, focus and input checks retained their cadence.

| Running / visible | X11 queries in 3 s | Reduction | Main thread voluntary switches/s | Idle client CPU % | Idle editor CPU % | Idle editor RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 / 1 | 23994 → 1431 | 16.77× | 3553 → 286 | 3.0 → 1.3 | 0.0 → 2.3 | 788 → 773 |
| 2 / 2 | 51772 → 3089 | 16.76× | 7869 → 552 | 9.3 → 6.0 | 0.7 → 3.3 | 1584 → 1562 |
| 2 / 1 | 49190 → 2855 | 17.23× | 5825 → 584 | 21.7 → 1.7 | 0.7 → 5.0 | 1597 → 1575 |
| 3 / 3 | 64600 → 4754 | 13.59× | 9988 → 591 | 10.3 → 4.0 | 0.7 → 9.7 | 2374 → 2358 |
| 3 / 1 | 42106 → 4763 | 8.84× | 10664 → 865 | 16.0 → 2.7 | 8.3 → 0.7 | 2386 → 2371 |

### Native interactions

The open column measures the newly added editor. Each gesture cell is FPS followed by time to first change in milliseconds. Only the first viewport receives input.

| Running / visible | Open ms | Orbit | Pan | Zoom |
| --- | ---: | ---: | ---: | ---: |
| 1 / 1 | 1091 → 1135 | 36.5 → 45.5 / 25 → 24 | 42.4 → 44.5 / 29 → 25 | 45.4 → 43.0 / 45 → 27 |
| 2 / 2 | 592 → 606 | 45.4 → 34.5 / 21 → 25 | 44.4 → 39.9 / 24 → 26 | 28.9 → 46.0 / 65 → 26 |
| 2 / 1 | — | 34.5 → 38.9 / 101 → 80 | 33.0 → 40.9 / 25 → 25 | 35.9 → 42.0 / 20 → 23 |
| 3 / 3 | 1207 → 911 | 37.0 → 22.9 / 23 → 94 | 44.5 → 30.0 / 23 → 38 | 36.5 → 32.9 / 20 → 40 |
| 3 / 1 | — | 19.9 → 47.0 / 103 → 39 | 29.9 → 48.5 / 31 → 22 | 31.5 → 50.9 / 34 → 22 |

### MCP

Median milliseconds across the instances and three rounds of calls. Execute reads the document revision. Previously one hub task awaited each project in turn. A single missed health reply could delay every other project by four seconds. Each process generation now checks its disk and control channel independently. The command path keeps its per-project document lock, edit gates and checkpoint handling.

| Running / visible | Execute | Inspect design | Screenshot | Save |
| --- | ---: | ---: | ---: | ---: |
| 1 / 1 | 36.1 → 24.2 | 31.7 → 50.0 | 295.1 → 318.7 | 166.0 → 174.4 |
| 2 / 2 | 23.7 → 24.0 | 77.2 → 45.9 | 397.1 → 326.6 | 236.6 → 190.4 |
| 2 / 1 | 22.6 → 22.2 | 24.4 → 32.0 | 368.4 → 303.2 | 233.8 → 171.8 |
| 3 / 3 | 48.8 → 29.8 | 31.3 → 53.8 | 351.7 → 355.2 | 206.6 → 253.0 |
| 3 / 1 | 24.9 → 16.0 | 23.3 → 30.7 | 371.4 → 293.1 | 270.1 → 166.7 |

### Browser

Sibling frames share immutable compiled code by hashed URL. The new frame still instantiates its own application. Chrome used SwiftShader in this headless run.

| Added frame | Engine ms | Engine speedup | Ready ms | Ready speedup | WASM resources |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 7192 → 6460 | 1.11× | 10528 → 9838 | 1.07× | 1 → 1 |
| 2 | 2213 → 1500 | 1.48× | 5572 → 5138 | 1.08× | 1 → 0 |
| 3 | 2147 → 1208 | 1.78× | 6364 → 4987 | 1.28× | 1 → 0 |

The baseline recorded a 300,845,223-byte WASM resource in each frame. The branch eliminated that resource in the second and third frames. This measures work avoided in each frame, including browser cache reads. It does not imply that the baseline transferred three copies over the network. Separate tabs and other origins do not take this path.

### Resource use with two running editors

Each value sums one class of processes. GPU process CPU in Chrome measures CPU consumed by SwiftShader and the compositor. Native GPU memory is the sum of the two editors’ framebuffer readings in MiB. The driver did not always supply per-process utilization, recorded as `-` in the raw data.

| Visible | Activity | GPUI CPU % | Editor CPU % | GPUI RSS MiB | Editor RSS MiB | GPU memory MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 2 | idle | 9.3 → 6.0 | 0.7 → 3.3 | 388 → 385 | 1584 → 1562 | 432 → 432 |
| 2 | orbit | 38.1 → 50.6 | 83.8 → 83.0 | 389 → 385 | 1586 → 1564 | 432 → 432 |
| 2 | pan | 18.2 → 20.4 | 84.3 → 86.5 | 389 → 385 | 1586 → 1564 | 432 → 432 |
| 2 | zoom | 23.0 → 16.9 | 64.1 → 91.9 | 389 → 385 | 1586 → 1564 | 432 → 432 |
| 1 | idle | 21.7 → 1.7 | 0.7 → 5.0 | 389 → 385 | 1597 → 1575 | 432 → 432 |
| 1 | orbit | 7.5 → 27.5 | 72.3 → 83.4 | 389 → 385 | 1597 → 1575 | 432 → 432 |
| 1 | pan | 7.1 → 2.2 | 59.5 → 85.1 | 388 → 386 | 1597 → 1575 | 432 → 432 |
| 1 | zoom | 6.6 → 2.7 | 68.2 → 81.6 | 388 → 385 | 1597 → 1575 | 432 → 432 |

| Visible | Activity | Chrome renderer CPU % | Chrome GPU process CPU % | Renderer RSS MiB | GPU process RSS MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| 2 | idle | 12.6 → 13.3 | 301.1 → 270.6 | 904 → 914 | 344 → 353 |
| 2 | zoom | 10.0 → 9.3 | 853.6 → 414.0 | 905 → 923 | 345 → 352 |
| 1 | idle | 6.6 → 5.3 | 115.3 → 101.4 | 896 → 906 | 341 → 342 |
| 1 | zoom | 11.3 → 9.6 | 786.2 → 811.8 | 894 → 904 | 338 → 339 |

### Interpreting the results

- With two visible editors, desktop queries fell 16.76× and voluntary switches on the two GPUI main threads fell 14.26×. With one of two visible, idle GPUI CPU fell 12.76×. The latter covers the clients alone. Summed client and editor idle CPU in that case went from 22.4% to 6.7% of one core.
- The two-visible zoom test improved from 28.9 to 46.0 FPS, with first change 2.5× faster. Orbit and pan slowed in the same run. Three visible editors showed worse first-change times in all three gestures. Timings on this shared machine varied with other jobs. The data does not establish a 10× improvement in end-to-end interaction.
- Each Linux editor draws to a native child window. No browser, WebGL context or screenshot stream sits between GPUI and that window. The desktop change targets discovery on X11. The browser figures cover the hub shell in Chrome with software WebGL2. They cannot establish performance on a hardware browser GPU, macOS or Windows.
- The same project still serializes document changes. Separate projects keep separate editor processes, remote mirrors and save destinations. The snapshot renderer opens a model once for all its views. There is no new geometry cache or shared mutable editor state.

### Empty desktop

To check sensitivity to the number of windows, run both binaries with `--count 2 --windows 0`. This time the branch ran first. These records carry `extra_windows=0` in the raw data. FPS is listed separately for each gesture.

| Running / visible | X11 queries in 3 s | Reduction | Main thread voluntary switches/s | Idle client CPU % | Orbit | Pan | Zoom |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 / 1 | 6624 → 755 | 8.77× | 1487 → 390 | 4.3 → 2.7 | 49.9 → 49.9 | 56.5 → 52.4 | 56.9 → 52.5 |
| 2 / 2 | 17108 → 1649 | 10.37× | 3480 → 710 | 6.0 → 4.3 | 50.0 → 40.0 | 48.0 → 47.5 | 43.0 → 41.9 |
| 2 / 1 | 17640 → 1415 | 12.47× | 2953 → 680 | 3.7 → 2.0 | 49.4 → 53.5 | 50.5 → 54.0 | 51.5 → 57.4 |

Removing the extra windows reduced the absolute amount of discovery work. The two-visible case still eliminated over 90% of those requests. Both runs showed lower orbit FPS with two visible editors. A reduction in window discovery overhead alone does not resolve this interaction slowdown.

## Repeated orbit test

The first run measured a single two-second gesture, always the first gesture after switching windows. To check for a persistent slowdown, repeat the same drag from the same camera. The test reads yaw and pitch on both sides of every timed gesture. It fails if the camera did not rotate or the viewport did not change. It also counts X11 tree and property queries during a separate drag, so tracing cannot inflate or depress measured FPS.

Run this command four times in baseline, revised, revised, baseline order with new output directories. Keep the hub fixed at `6951eb7c98` to isolate client changes. Both clients use the fast profile. The test starts two visible editors and includes the first gesture in the results.

```sh
python3 test/e2e/solidcraft-multi-perf.py "$hub" "$client" "$(mktemp -d)/orbit" --count 2 --orbit-rounds 6
```

The revised client listens for container child changes and no longer asks for every frame and title at each tick. An active drag in either pane defers timer-driven discovery for up to four seconds. A new root window, a change in the host or a missing frame still triggers discovery immediately on the next tick. Focus and dialog ownership come from one X11 focus sample. The editor still renders its own frames.

| Run | Orbit FPS by trial | Median FPS | Median first change (ms) | Idle queries (3 s) | Queries during traced gesture |
| --- | --- | ---: | ---: | ---: | ---: |
| oldA | 50.9, 45.9, 45.4, 45.0, 48.4, 54.5 | 47.15 | 43.0 | 55384 | 42853 |
| newB | 51.9, 56.9, 54.9, 56.0, 56.0, 56.4 | 56.0 | 29.5 | 2628 | 1238 |
| newC | 52.4, 52.9, 51.4, 55.0, 53.5, 55.4 | 53.2 | 29.5 | 2289 | 1254 |
| oldD | 55.0, 55.9, 56.0, 56.4, 56.9, 56.4 | 56.2 | 29.0 | 57190 | 42248 |

Over 12 drags per client version, median orbit FPS was 54.75 on main and 54.95 with the revised pane. Median first change was 30.0 and 29.5 ms respectively. All 24 drags changed the camera. The previous 34.5 FPS result did not recur. The difference between the two baseline runs illustrates the variation on this shared host. These results support parity in this workload, without establishing a general increase in FPS.

The traced gestures included 85,101 tree and property queries on main and 2,492 on the revised pane, a 34.15× reduction. Idle queries fell from 112,574 to 4,917 across two three-second intervals, a 22.89× reduction. Median main-thread voluntary context switches during orbit fell from 8,967.5 to 578 per second. The [raw records](solidcraft-multi-perf.jsonl) for this comparison have a `run` field. The earlier records have a `build` field.

## Correctness checks

The benchmark requires a painted child for each selected file and distinct viewport positions. It checks that every concurrent tool call succeeded, opens the saved archives to verify format 110 and the expected widths, checks the STEP headers, and maps a transient dialog for each PID. In Chrome it verifies three distinct linear memories and changes and saves a different width in each project.

The targeted Rust runs covered 89 hub and 21 GPUI tests. All 435 web tests passed. The pane E2E passed 17 checks, including resize and detach with no blank frames. The co-editing suite covered dirty buffers, undo and redo, rapid edits, remote conflict handling and byte-preserving clean close of the format-95 fixture. Its code-mode run also passed.

A second co-editing run supplied all three benchmark saves via repeated `--legacy-sc` arguments. Each opened clean and had the same SHA-256 before opening and after closing. The full co-editing run passed again.

## Warm pictures and warm web opens

`viewer_render` of a mechanical file keeps its headless `solidcraft-cli` for the next picture from the same folder (`solidcraft/render.rs`): at most two programs, each emptied after its answer and closed after five minutes unused, and none kept after a file over 32 MB. The file is read from the disk each time. Most of a cold picture is the program making its GPU device and shaders. Median of six interleaved runs with 0.79.0 on a busy desktop, 1200 x 900, one view, from start to picture:

| Model | New program, with grid | Warm program, no grid |
| --- | ---: | ---: |
| 1.4 MB STEP saved as `.sc` | 1339 ms | 341 ms |
| 0.7 MB STEP saved as `.sc` | 1386 ms | 252 ms |
| 6 MB STEP | 1575 ms | 487 ms |

The first picture still pays for the start. Pictures have no ground grid: the first model's PNG goes from 1,030,221 to 118,813 bytes.

The SolidCraft Web frame turns to another file in the engine it already runs (`openAnother` in `solidcraft/web.rs`), when the only design open is the one the frame opened or saved and nobody touched it since. Edited designs, designs with linked files and STEP XML assemblies get a new frame, as before. In headless Chrome with software WebGL, the 1.4 MB and 0.7 MB designs took 0.9 to 4.3 s warm against 7.5 to 7.8 s in a new frame. `test/e2e/solidcraft-web-switch-e2e.py` checks the switches and that a save reaches the right file.
