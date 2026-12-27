# Remote & Multi-Machine Architecture Proposal

> Status: **Approved — Phase 0, Phase 1, and Home P1 landed & verified (39/39 two-Boat HTTPS rehearsal at `d359007616`); Phase 2, Home P2, and Remote KiCad access in progress.**
> Measured against Backplane `b523f965ef` (`native/host`, `native/gpui`, `mobile/ios`, `web/`) and compared with T3 Code (`pingdotgg/t3code`).

## 1. Summary

Remote Backplane sessions (a linked desktop app, a phone, or the web UI over Tailscale) feel slow because of four compounding structural issues:

1. **No client-side state replica or resume cursor.** Switching threads or reconnecting discards state and re-fetches full views or full RPC waterfalls from scratch. Switching hubs in the desktop app (`native/gpui/src/hubs.rs`) relaunches the entire OS process.
2. **Uncompressed, redundant wire payloads.** Neither `?view=1` (desktop CBOR) nor `?data=1&enc=json` (phone/web JSON) negotiates WebSocket compression (`permessage-deflate` or `zstd`). In `?view=1`, `view.open` explicitly clears the delta history (`c.sent.clear()` in `native/host/src/session/mod.rs:184`), forcing a **204 KB** full-screen resend on every single thread switch. In `?data=1`, cold connect downloads both `threads.list` (43 KB) and `sidebar.sections` (29 KB) uncompressed.
3. **Serialized round-trips and uncached server work.** Opening a thread on `data/1` fires **7 sequential RPCs** (`subscribe`, `thread.entries`, `thread.work`, `thread.queue`, `thread.picker`, `thread.buy`, `viewer.rail`). `thread.buy` runs an uncached `fab.look` taking **~482 ms** on every open/switch. Streaming replies on `?view=1` perform a 1.5-RTT poll loop (`view.changed` -> `view.update` -> full view re-render + diff) at 10 Hz.
4. **Subprocess-per-call hub-to-hub transport.** Linked-machine calls (`/far/rpc`, `/far/log`, `/far/push`, `viewer.pull`) in `native/host/src/net/botnet.rs` write the request body to a `0600` temp file with `fsync()`, spawn a fresh `curl` process with `Connection: close`, and long-poll binary board plots as **base64 inside JSON** (+33% bloat).

Applying T3 Code's multi-machine architecture plus first-class wire-data minimization cuts typical remote interactions by **85–97% in wire bytes** and turns thread/machine switches into **0 ms instant cached paints** (with <1-RTT background delta sync).

---

## 2. How Backplane Works Today

### 2.1 Current Topology & Protocols

Backplane currently maintains **three separate remote protocols** with different trade-offs and no shared client-side replica:

```mermaid
flowchart LR
    subgraph Desktop["Remote GPUI Desktop"]
        G1["1 WS (?view=1, dict-CBOR, uncompressed)\nProcess relaunch on hub switch"]
    end
    subgraph PhoneWeb["iOS / Android / Web UI"]
        P1["1 WS (?data=1&enc=json, raw JSON)\nNo resume cursor, cache wiped on hub switch"]
    end
    subgraph HubA["Hub A (Local / Home)"]
        HA["Presenter + Model + FarStore\n(in-memory mirrors of Hub B)"]
    end
    subgraph HubB["Hub B (Linked Machine)"]
        HB["Owning Hub\n(Projects, Agents, KiCad)"]
    end

    G1 <-->|"view.open (204 KB)\nview.changed -> view.update (10 Hz)"| HA
    P1 <-->|"7 RPCs/switch\nBase64 images over WS"| HA
    HA <-->|"net/botnet.rs: fsync temp file +\nspawn curl (Connection: close)\nviewer.pull 900ms long-poll + base64"| HB
```

### 2.2 Where Time and Bytes Go (Root Causes in Code)

| Area | Current Behavior | Code Location |
|---|---|---|
| **Hub switching (Desktop)** | Rewrites `hubs.json` and **relaunches the GPUI binary** (`Command::new(&app)`). Only one hub connection exists at a time. | `native/gpui/src/hubs.rs`, `native/gpui/src/main.rs:132` |
| **Hub switching (iOS/Android)** | `reset()` clears all memory state and **deletes the disk cache file** before reconnecting cold. | `mobile/ios/Backplane/DataClient.swift:234-239` |
| **Thread switching (GPUI `?view=1`)** | `Command::Select` clears `view_id` and sends `view.open`. Hub runs `if m == "view.open" { c.sent.clear(); }`, defeating `viewDelta` and resending the entire sidebar + thread tree (~204 KB) every switch. | `native/gpui/src/hub.rs:228`, `native/host/src/session/mod.rs:184` |
| **No-op / streaming updates (`?view=1`)** | Hub sends `view.changed` -> GPUI sends `view.update` -> hub re-renders full view & diffs. Even an unchanged `view.update` emits **11.8 KB / 20 delta ops**. Streaming at 10 Hz costs 1.5 RTTs + full re-render per tick. | `native/host/src/wire/mod.rs:175-245`, `native/host/src/delta.rs` |
| **Thread switching (`data/1`)** | Fires `unsubscribe` + `subscribe` + `thread.entries` + `thread.work` + `thread.queue` + `thread.picker` + `thread.buy` + `viewer.rail` (7–8 RPCs). No `sinceSeq` resume; returning to a thread reloads all 40 entries. | `mobile/ios/Backplane/DataClient.swift:675-690`, `web/src/app.ts:795-860` |
| **Uncached `thread.buy`** | Calls `fab.look` on every thread open/switch, taking **~482 ms** on a KiCad project even when nothing changed. | `native/host/src/data/ext.rs:295-296` |
| **Duplicate sidebar data (`data/1`)** | Cold connect fetches both `threads.list` (43 KB) and `sidebar.sections` (29 KB) uncompressed, plus `open_ask_counts()` scans 4,000 log lines and `thread_json()` pages `events.jsonl` per thread for previews. | `native/host/src/data/mod.rs:63-91` |
| **Viewer / board payloads** | `viewer.watch` explicitly resets per-connection held chunks on every open ("Each watch starts afresh"). Leaving and re-opening an unchanged board resends 100% of plot chunks. | `docs/PHONE-DATA.md:98`, `native/host/src/kicad/plot.rs` |
| **Images & attachments** | `message.image` and `attachment.get` send up to 8 MiB as **base64 inside JSON** over the WebSocket (+33% bloat, no content-addressed cache). | `mobile/ios/Backplane/DataClient.swift:929-935` |
| **Subagent drill-down** | `subscribe {topic: "sub"}` pushes the **entire `sub_view`** (up to 300 entries) on every step. | `docs/PHONE-DATA.md:149` |
| **Hub-to-hub `/far/*`** | Every RPC writes a `0600` temp file with `fsync()`, spawns `curl` with `Connection: close`, sends uncompressed JSON. `viewer.pull` long-polls every 900 ms and base64-encodes binary CBOR plots inside JSON. Live streamed text is dropped (`farsync.rs:110`). | `native/host/src/net/botnet.rs:68-90`, `native/host/src/net/farview.rs:51-64`, `native/host/src/net/farsync.rs:110` |
| **WebSocket compression** | **None.** Neither `wire/mod.rs` nor `data/mod.rs` enables `permessage-deflate` or `zstd` framing. | `native/host/src/wire/mod.rs:201`, `native/host/src/data/mod.rs` |

---

## 3. Measured Baseline (Step 2)

### 3.1 Methodology

- **Setup:** Headless `backplane-hub` (`b523f965ef`) on a synthetic home (15 projects, 120 threads: 15 pinned, 35 active, 70 settled; two 50-message/50-tool-call threads `t000` and `t001`; one KiCad project containing `ecc83-pp.kicad_pcb` and `ampli_ht.kicad_sch`).
- **Client machine:** Headless Python RFC-6455 WebSocket + dict-CBOR/JSON client running on a second machine over Tailscale direct LAN (**14 ms RTT** measured via `tailscale ping`).
- **WAN / Cellular projections:** Derived from measured direct WAN Tailscale RTT to a cloud VM (**81 ms RTT**) and typical DERP / mobile LTE (**150 ms RTT**).
- **Compression reference:** Exact `zlib` (level 6, equivalent to `permessage-deflate`) measured on the captured raw RX payloads.

### 3.2 Measured Numbers: Latency & Bytes per Action

| Action | Protocol | RPCs / RTTs | Measured Latency (14 ms LAN) | Projected WAN (81 ms) | Raw Wire RX | `gzip`/`deflate` RX | Compression Ratio |
|---|---|---:|---:|---:|---:|---:|---:|
| **Cold connect (`hello`)** | `data/1` JSON | 1 WS + 1 | 16.4 ms | ~165 ms | 1,473 B | 709 B | 2.1x |
| **Cold sidebar / lists** | `data/1` JSON | 6 RPCs | 65.4 ms | ~520 ms | **81,005 B** | 5,210 B | **15.5x** |
| **Cold sidebar (`threads.list` only)** | `data/1` CBOR | 1 RPC | 26.6 ms | ~100 ms | 32,489 B | 1,962 B | 16.6x |
| **Open thread `t000` (KiCad project)** | `data/1` JSON | 7 RPCs | **528.7 ms** *(481.7 ms `thread.buy`)* | **~1,060 ms** | **16,848 B** | 2,612 B | **6.5x** |
| **Switch `t000` -> `t001` (non-KiCad)** | `data/1` JSON | 8 RPCs | 68.5 ms | ~660 ms | 17,014 B | 2,656 B | 6.4x |
| **Switch back `t001` -> `t000`** | `data/1` JSON | 8 RPCs | **546.3 ms** *(487.0 ms `thread.buy`)* | **~1,140 ms** | **16,894 B** | 2,667 B | 6.3x |
| **Cold connect + `view.open(recent)`** | `view=1` CBOR | 1 WS + 1 | 95.8 ms | ~250 ms | **157,188 B** | 14,119 B | **11.1x** |
| **Open thread `t000` (`view.open`)** | `view=1` CBOR | 1 RPC | 76.9 ms | ~150 ms | **204,205 B** | 23,890 B | **8.5x** |
| **Switch `t000` -> `t001` (`view.open`)** | `view=1` CBOR | 1 RPC | 60.3 ms | ~135 ms | **204,622 B** | 24,011 B | **8.5x** |
| **Switch back `t001` -> `t000`** | `view=1` CBOR | 1 RPC | 56.7 ms | ~130 ms | **204,350 B** | 23,928 B | **8.5x** |
| **No-op `view.update` (0 changes)** | `view=1` CBOR | 1 RPC | 26.5 ms | ~95 ms | **11,762 B** *(20 ops)* | 1,899 B | 6.2x |
| **40-step streaming reply (4 s, 3 KB)** | `view=1` CBOR | 40 cycles (80 RTTs) | stalls >4s on WAN | stalls >8s on WAN | **~470+ KB** *(>=40 × 11.8 KB)* | ~76 KB | — |
| **40-step streaming reply (4 s, 3 KB)** | `data/1` JSON | 40 pushes (0 RTTs) | real-time | real-time | **~6.2 KB** | ~2.1 KB | 3.0x |
| **Viewer: Board 1st open (`ecc83-pp`)** | `data/1` CBOR | 1 RPC + push | 818.6 ms | ~890 ms | **18,003 B** | 8,713 B | **2.1x** |
| **Viewer: Board 2nd open (unchanged)** | `data/1` CBOR | 1 RPC + push | 819.0 ms | ~890 ms | **18,003 B** *(100% resent)* | 8,713 B | 2.1x |
| **Viewer: Schematic (`ampli_ht`)** | `data/1` CBOR | 1 RPC + push | 841.0 ms | ~910 ms | **81,728 B** | 37,941 B | **2.2x** |
| **Viewer: Schematic via `/far/rpc` pull** | JSON + base64 | long-poll | +24.6 ms/poll | +160 ms/poll | **108,972 B** *(+33%)* | 49,500 B | — |
| **Hub-to-hub `/far/rpc` (per call)** | `curl` + `fsync` | new TCP + close | **24.6 ms** *(vs 6.4 ms WS)* | **~175 ms** | JSON uncompressed | — | — |

*(Note: A real complex PCB like the KiCad "video" demo board is **528 KB** uncompressed CBOR — **~704 KB** over `/far/rpc` base64 — resent in full on every viewer re-open. On a real 1.8 GB / 2.5M-line `events.jsonl`, `open_ask_counts()` and per-thread `m.page()` preview scans add further server latency on `threads.list`.)*

---

## 4. What T3 Code Does Better (Step 1)

From `pingdotgg/t3code` (`packages/client-runtime`, `apps/server/src/orchestration-v2`, `docs/internals/{connection-runtime,remote,performance-regressions,environment-auth}.md`):

1. **Multi-environment connection supervisor (`packages/client-runtime/src/connection/`):**
   - Clients (web, desktop, mobile) maintain **one independent multiplexed connection per environment** in a shared `EnvironmentRegistry` + `EnvironmentSupervisor`. Switching machines or projects never relaunches the app or drops other machines' sockets.
   - Each environment holds an **ordered route list** (loopback -> LAN -> Tailscale -> relay). The driver picks the first working route, learns new LAN/tailnet routes from the server descriptor, and the supervisor probes better routes in the background to upgrade seamlessly without dropping a live session.
   - **Dead-socket detection** on wake/foreground: if a probe goes unanswered for 500 ms (2.5 s off-LAN), it hits the public descriptor over a fresh HTTP request; if the host answers while the socket is silent, the socket is replaced immediately.
2. **Separated Shell vs Thread-Detail Streams with Sequence-Cursor Resume:**
   - **Shell stream (`ShellStream.ts`):** Sends only active navigation rows (active + pinned + newest 25 settled threads; idle subagents and older settled threads omitted and counted per project). Reconnect sends `resumeFrom: lastSequence` + `knownProjectIdentities` SHA-256 digest: if the gap is `<= 1,000` events and `<= 8 MiB`, the server replies `{resumable: true}` (~200 B) and streams only missed deltas.
   - **Thread detail stream (`ThreadStream.ts`):** Bounded initial window (~1 MiB / 10 turns / 75–500 rows) with a `historyCursor` for lazy older pages. Resume replays up to 128 events / 1 MiB before falling back to a bounded snapshot.
   - **Wire slimming:** Omits raw command output, tool result bodies, and inline diffs at the wire boundary (loaded on demand when expanded); uses `compactIds` (ID table), `dedupeBodies`, and `deferWork` (collapse finished work groups until expanded).
   - **Separate live command output channel (`CommandOutputHub`):** Raw stdout/stderr never enters the event log or thread stream; it streams only when a user expands a running command row.
3. **Client-Side Replica, 5-Minute Idle Cache, and Running-Thread Keep-Alive (`state/shell.ts`, `state/threads.ts`):**
   - Mounted views share one live subscription; unmounting a thread retains its projected state and replay cursor in memory (and on disk for settled threads) for **5 idle minutes**, so back-navigation paints in **0 ms** and resumes with ~200 B.
   - Desktop keeps subscriptions mounted for **every currently running thread** across all enabled environments, so clicking a working thread needs zero replay.
   - Mobile uses **steady shells** (`steadyShells.ts`): cached rows paint on frame 1 and avoid jumping one-by-one as environments finish syncing.
4. **CI-Enforced Transfer Budgets (`TransferBudgetReport.integration.ts`):**
   - Every PR is gated on exact decoded/wire byte ceilings (e.g., idle thread resume `<= 200 B`, shell subscribe `<= 200 B`, short turn resume `<= 13 KB`, ordinary turn total wire `<= 7 KB`, `perMessageDeflate: true`).

---

## 5. Proposed Architecture (Step 3)

### 5.1 High-Level Design

```mermaid
flowchart TB
    subgraph Client["Any Client (GPUI Desktop, iOS, Android, Web)"]
        SM["Connection Supervisor\n(1 multiplexed WS per paired hub\nordered routes: loopback -> LAN -> tailnet)"]
        Cache["Client Replica & Content-Addressed Cache\n• Shell store (projects + active/pinned + 25 settled)\n• Thread LRU (5-min TTL + running-thread keep-alive)\n• Blob/Chunk cache (hash -> plot chunks, meshes, images)"]
        UI["UI (0 ms paint from Replica;\nbackground delta sync)"]
        UI <--> Cache
        Cache <--> SM
    end

    subgraph HubA["Hub A (Machine 1)"]
        W1["Unified data/2 WS\n(CBOR + zstd/deflate, seq cursors,\nbundled thread.open, push deltas)"]
        H2H["Persistent Hub-to-Hub Link\n(1 multiplexed binary WS + zstd;\nreplaces curl + fsync + viewer.pull)"]
    end

    subgraph HubB["Hub B (Machine 2)"]
        W2["Unified data/2 WS"]
    end

    SM <-->|"Direct WS (CBOR + zstd/deflate)"| W1
    SM <-->|"Direct WS (when reachable on tailnet)"| W2
    W1 <--> H2H
    H2H <--> W2
```

### 5.2 Five Core Pillars

#### Pillar 1: One Multiplexed Connection per Machine (Zero Relaunch, Direct Tailnet)
- **Desktop (`native/gpui`), Phones, and Web** replace their single-hub connection with a **multi-hub `ConnectionSupervisor`** (modeled on T3 Code's `supervisor.ts` + `registry.ts`):
  - Keep one persistent WebSocket per enabled hub (this computer + paired tailnet machines).
  - Switching machines in the sidebar simply switches the active store view — **no GPUI process relaunch, no iOS cache wipe**.
  - **Ordered routes per hub** (loopback -> LAN -> Tailscale direct -> always-on relay): prefer direct tailnet connections to the owning hub whenever reachable, falling back to hub-to-hub forwarding only when a peer is behind NAT/reverse-tunnel.
  - **Dead-socket wakeup probe** on laptop/phone wake: 500 ms probe + `/hello` liveness check replaces dead sockets immediately instead of waiting 40 s for watchdog timeout.
- **Hub-to-hub transport (`native/host/src/net/`):**
  - Replace `net/botnet.rs`'s `fsync` temp file + `curl` subprocess + `Connection: close` with a **persistent multiplexed binary WebSocket (CBOR + zstd)** per linked peer (authenticated with the existing HMAC peer secret at upgrade).
  - Eliminates the 24.6 ms/call `curl`+TCP overhead, eliminates `viewer.pull`'s 900 ms long-poll + base64 bloat, and enables live streamed text (`live` deltas) across linked machines (`farsync.rs:110`).

#### Pillar 2: Unified Protocol (`data/2` negotiated via `hello.features`) with Sequence Cursors & Deltas
- **Single-RTT `shell.sync`:** Replaces the 6-RPC cold connect waterfall (`projects.list` + `threads.list` + `sidebar.sections` + `bots.list` + `locks.list`) with one `shell.sync {afterSeq?, projectIdentitiesHash?, omitOlderSettled: true, omitIdleSubagents: true}` call:
  - Returns `{resumable: true}` (~150 B) if the client's cached shell is within replay budget (`<= 1,000` events and `<= 4 MiB`), followed by missed deltas.
  - Eliminates sending the thread list twice (`threads.list` + `sidebar.sections`).
  - Older settled threads (>25 newest) load lazily when the user expands a project's Settled shelf.
- **Single-RTT `thread.open` bundle:** Replaces the 7-RPC thread-open waterfall (`subscribe` + `entries` + `work` + `queue` + `picker` + `buy` + `rail`) with one `thread.open {thread, afterSeq?, limit: 40}` call that subscribes AND returns:
  - If `afterSeq` is current: `{sub, resumable: true, delta: [...]}` (**< 500 B**).
  - If cold: bounded recent window (40 entries / `<= 100 KB` decoded) + `historyCursor` + inline `{work, queue, buy, rail}` metadata (with `picker` loaded lazily when the user opens the model picker, not on every thread switch!).
- **Incremental pushes everywhere:**
  - `sub` topic sends incremental step appends instead of resending all 300 entries on every step.
  - The hub pushes each posted assistant block as a single `entry`. Turn and tool updates remain live while the agent writes.
- **Server-side hot-path fixes:**
  - Cache `fab.look` (`thread.buy`) in memory keyed by project root + directory/file mtimes (drops **482 ms -> < 1 ms**).
  - Maintain `open_asks` and `last_preview` incrementally in `Model` (zero `events.jsonl` disk scans on `threads.list` / `projects.list`).

#### Pillar 3: Client-Side Replica, LRU Cache, and Prefetch
- **Persistent shell replica** (SQLite/JSON on disk per hub key, never wiped on hub switch): cold launch paints projects and threads on **frame 1 (0 ms)** before the socket even finishes connecting.
- **Thread LRU cache (in-memory + bounded disk):**
  - Keep the last **20 opened threads** (and their `lastSeq` + `historyCursor`) in memory for 5+ idle minutes.
  - **Running-thread keep-alive (desktop):** Keep subscriptions alive for threads currently in `working` state across connected hubs so clicking a live agent paints instantaneously with zero replay.
  - **Smart prefetch:** On idle (200 ms after paint), prefetch the top 3 active/pinned neighbour threads' latest page at low priority if not already cached.
- **Optimistic UI:** Sending a message, pinning, settling, or switching threads updates the local replica immediately and reconciles with the hub's authoritative event via `clientId`.

#### Pillar 4: Wire-Data Minimization (First-Class Invariant)
1. **Transport compression:**
   - Enable **`zstd` (level 3, optional shared dictionary)** on binary WebSocket frames for native clients (GPUI, iOS, Android, hub-to-hub) and standard **RFC 7692 `permessage-deflate`** for browsers (`web/`).
   - Measured savings on real captured frames: **15.5x** on `data/1` lists (81 KB -> 5.2 KB), **6.5x** on thread opens (16.8 KB -> 2.6 KB), **8.5–11x** on `?view=1` views, **2.1x** on binary CBOR PCB/schematic plots.
2. **Binary CBOR everywhere (drop `enc=json`):**
   - Use Backplane's dict-CBOR (or plain CBOR + zstd) on iOS, Android, and Web (`web/src/viewers/cbor.ts` already has a CBOR decoder!). Removes JSON key verbosity and quoting overhead.
3. **Content-addressed caching for viewers, images, and blobs:**
   - **2D Plots (Board / Schematic / Gerbers):** Hash each chunk by `blake3_64(chunk)` (or existing `sig` + `d` hash). Clients persist a bounded LRU of chunk hashes across `viewer.watch` switches and send a compact `keptChunks` list/bloom filter on `viewer.watch`. Re-opening an unchanged board sends **0 chunk bytes** (~200 B header instead of 18–528 KB!).
   - **3D Meshes & Parts:** Extend `kept` from a single `(key, mesh_id)` to a persistent client-side cache of `(part_hash)` IDs across watches, so common footprints (0402 resistors, QFN packages, connectors) are sent **once ever** across all boards.
   - **Images & Attachments:** Replace base64-in-JSON `message.image` / `attachment.get` with content-addressed HTTP `GET /blob/<sha256>` with `Cache-Control: private, max-age=31536000, immutable` and `ETag` (and optional `?w=800&fmt=webp` thumbnailing for chat previews). Saves **33% base64 overhead** + **100% on repeat views**.
4. **Lazy loading & paging:**
   - History pages capped at **40 entries / 100 KB decoded**; older pages fetched on scroll-up via `historyCursor`.
   - Large tool outputs (>2 KB) and git diffs omitted from initial thread load and fetched on expand (`entry.body {entry}`).
   - `thread.picker` fetched only when the picker menu opens, not on every thread switch.

#### Pillar 5: Byte Budgets per Interaction (Enforced in CI)
Add a Rust integration test (`native/host/src/data/budget_tests.rs`, modeled on T3 Code's `transferBudgetV2.integration.test.ts`) that fails CI if any interaction exceeds its wire byte ceiling:

| Interaction | Before (Measured Raw) | After (Target Budget, Compressed Binary) | Reduction |
|---|---:|---:|---:|
| **Cold connect + lists (120 threads)** | 82.5 KB (`data/1`) / 157 KB (`view=1`) | **<= 6 KB** (cold) / **<= 500 B** (warm resume) | **-93% / -99.4%** |
| **Open thread (50 msgs, cold)** | 16.8 KB (`data/1`) / 204 KB (`view=1`) | **<= 3 KB** | **-82% / -98.5%** |
| **Switch to cached thread (warm)** | 16.9 KB (`data/1`) / 204 KB (`view=1`) | **<= 500 B** *(0 ms paint + delta)* | **-97% / -99.8%** |
| **Switch machines / hubs** | 361 KB + process relaunch | **<= 500 B** *(already connected)* | **-99.9%** |
| **Streaming reply (3 KB, 40 ticks)** | ~470 KB (`view=1`) / 6.2 KB (`data/1`) | **<= 2.5 KB** | **-99.5% / -60%** |
| **Re-open unchanged board (`ecc83-pp`)** | 18.0 KB *(528 KB complex board)* | **<= 400 B** *(content-addressed chunks)* | **-98% / -99.9%** |
| **Board/schematic over linked machine** | 109.0 KB *(base64 long-poll)* | **<= 38 KB** *(1st)* / **<= 400 B** *(re-open)* | **-65% / -99.6%** |
| **Chat image (1 MB PNG, 2nd view)** | 1.33 MB *(base64 over WS)* | **0 B** *(immutable `/blob/<hash>`)* | **-100%** |

### 5.3 Expected Latency Gains (Before vs After)

| Interaction | Before (14 ms LAN) | After (14 ms LAN) | Before (81 ms WAN) | After (81 ms WAN) | Before (150 ms LTE/DERP) | After (150 ms LTE/DERP) |
|---|---:|---:|---:|---:|---:|---:|
| **Cold connect -> usable sidebar** | 82 ms | **~35 ms** *(0 ms cached)* | ~685 ms | **~170 ms** *(0 ms cached)* | ~1,250 ms | **~310 ms** *(0 ms cached)* |
| **Open thread (cold, KiCad proj)** | **529 ms** | **~25 ms** | **~1,060 ms** | **~95 ms** | **~1,600 ms** | **~170 ms** |
| **Switch thread (warm/cached)** | **546 ms** (`data/1`) / 60 ms (`view=1`) | **0 ms paint** *(~15 ms sync)* | **~1,140 ms** | **0 ms paint** *(~85 ms sync)* | **~1,700 ms** | **0 ms paint** *(~155 ms sync)* |
| **Switch machine / hub (Desktop)** | ~2,500 ms *(relaunch)* | **0 ms paint** | ~3,500 ms *(relaunch)* | **0 ms paint** | ~5,000 ms *(relaunch)* | **0 ms paint** |
| **Re-open unchanged board viewer** | 819 ms | **0 ms paint** *(~15 ms check)* | ~890 ms | **0 ms paint** *(~85 ms check)* | ~960 ms | **0 ms paint** *(~155 ms check)* |

---

## 6. Phased Migration Plan

Every phase is independently shippable, gated by `hello.features` capability negotiation so older clients/hubs never break:

- **Phase 0 — Safe Quick Wins (1–2 days, zero protocol break):**
  1. Cache `fab.look` (`thread.buy`) in memory by project root + mtime (**482 ms -> <1 ms**).
  2. Fix `native/host/src/session/mod.rs:184` (stop clearing `c.sent` on `view.open`, keep per-target delta bases, and remove volatile timestamps causing 11.8 KB no-op `view.update`s).
  3. Maintain `open_asks` and `last_preview` incrementally in `Model` (stop scanning 4,000 lines of `events.jsonl` on `threads.list`).
  4. Fix `DataClient.swift:589` N+1 sequential parent-thread fetch.
- **Phase 1 — Wire Compression, Bundled Reads, & Byte Budgets (3–4 days):**
  1. Add `permessage-deflate` (RFC 7692) and optional `zstd` binary framing on `/ws` (`data/1` and `view=1`).
  2. Add `shell.sync` and `thread.open` bundled RPCs with `afterSeq` resume cursors + lazy `thread.picker`.
  3. Add CI byte-budget integration test (`native/host/src/data/budget_tests.rs`).
- **Phase 2 — Client-Side Replica, LRU Cache, & Multi-Hub Without Relaunch (1 week):**
  1. Add multi-hub `ConnectionSupervisor` + per-hub disk/memory replica in `native/gpui`, `mobile/ios`, `mobile/android`, and `web/`.
  2. Remove process relaunch on hub switch in `native/gpui` and cache wipe on hub switch in `DataClient.swift`.
  3. Add 5-minute thread LRU cache, running-thread keep-alive (desktop), and neighbour prefetch.
- **Phase 3 — Content-Addressed Viewer/Blob Cache & Persistent Hub-to-Hub Link (1 week):**
  1. Persistent `keptChunks` / `keptParts` hash cache across `viewer.watch` switches (2D plots + 3D parts).
  2. Serve chat images/attachments via immutable `/blob/<sha256>` HTTP route instead of base64-in-JSON over WS.
  3. Replace `net/botnet.rs`'s `curl` + `fsync` + `viewer.pull` long-poll with a persistent multiplexed binary WS (CBOR + zstd) between linked hubs, and forward live streamed text.
- **Phase 4 — Remote GPUI Protocol Convergence (optional follow-up):**
  - Move remote GPUI windows off `?view=1` (server-rendered view trees) onto the unified `data/2` replica protocol so desktop, web, iOS, and Android share one fast, tiny, cacheable sync engine.

---

## 7. Coordination & Risks

- **Client-owning lanes:** Coordinate with the **Web UI swarm** (`r1795118282-2183094`) on `web/src/ws.ts` (`permessage-deflate`, binary CBOR, `thread.open` bundle, client cache) and the **right-rail lead** (`t1795118208-1286`) so `viewer.rail` rides inside `thread.open` and stays authoritative.
- **Backward compatibility:** All new RPCs (`shell.sync`, `thread.open`, `/blob/<hash>`, `keptChunks`, `zstd` framing) are advertised in `hello.features`; older clients keep working on `data/1` and `view=1` unchanged.
- **Stale cache / offline UX:** Separate transport health from data freshness (as T3 Code does): cached shells and threads render immediately with a subtle offline/syncing indicator, never silently overwriting newer live events.
- **Memory bounds:** Cap client thread LRU (e.g., 20 threads / 10 MB) and viewer chunk cache (e.g., 50 MB) so mobile devices stay well within iOS/Android memory limits.
- **Security:** `/blob/<sha256>` still enforces hub auth (cookie or Bearer token) and never serves files outside authorized thread/project scope; direct tailnet route upgrades verify the hub's identity (`/hello` + paired credential) before sending any token.

---

## 8. Decisions Needed Before Building

1. **Direction confirmation:** Does the 5-pillar architecture (multi-hub supervisor without relaunch, `shell.sync`/`thread.open` with sequence cursors, client replica + LRU cache, `zstd`/`permessage-deflate` + CBOR + content-addressed viewer/blob cache, persistent binary hub-to-hub link) match what you want?
2. **GPUI remote path (Phase 4):** Should we keep remote GPUI on `?view=1` (with compression + fixed `viewDelta` + no relaunch) for now, or plan to converge remote GPUI onto the `data/2` client replica as well?
3. **Phase 0 quick wins:** Good to land the 4 zero-risk quick wins (`fab.look` cache, `c.sent.clear()` fix, incremental `open_asks`/`preview`, iOS N+1 fix) immediately while we finalize Phase 1–3?

---

## 9. One Home for the Uberbot Across Machines

> Status: **Approved 2026-11-20 — being built (Home P1, P2); the person's decisions in 9.7.** Requirement: one machine holds the uberbot (Bub), the bots and their state; every
> other machine of the person shows the same conversation live and sends to the one Bub; settings and history are shared; the home can move.

### 9.1 What exists and is reused (`native/host/`)

| Need | Existing piece | State |
|---|---|---|
| One home holds Bub, bots, rooms, hooks, mail, memories, routines, vault, APNs, paired devices | `net/homemove.rs` (`home.move`, `home.status`, settings `home.at` / `home.here`): copy → check → switch → retire, undone when the check fails | Works (the move to boat-hub) |
| Clients find the home | `hub.offer` (a client adds the holder by itself); the clients' home failover (GPUI `hub.rs`, `DataClient`) | Works |
| Bub's state on every machine, and who holds the conversation | `bots/uber.rs` + `bots/world.rs`: ops (memory, space, page, persona, routines) folded into registers; a lease `{holder, term}` (`lease`, `holder_me`, `b_lease`); `bots.uber_home`, `bots.uber_join`, `bots.pin` | Signed `uber.sync` exchanges missing ops by origin and sequence. Manual moves advance the lease term. |
| Threads and history of other machines | `net/feed.rs` → `net/outbox.rs` (one push at a time, backoff, gap pull) → `net/farsync.rs` → `net/farstore.rs` (mirrors outside `events.jsonl`) | Works; **streamed text is dropped** (`farsync.rs`) |
| Sending to another machine, held while it is away | `net/farsend.rs`, the outbox's held sends and launches | Works |
| Bots and rooms across machines | `bots/far.rs`, `bots/mesh.rs` (machine ids) | Works |
| Accounts on every machine | `settings/accounts_sync.rs` (long-lived sync tokens over the signed link) | Works, accounts only |
| One project list | `docs/ALWAYS-ON.md` section 5 (registry at the home, D7) | Partly built |
| Trust | the signed owner link (`net/peering`, `net/owner.rs`), pairing, the tailnet | Works |

### 9.2 Three kinds of data

1. **One owner, called through (never copied):** running Bub's turns, the vault and every secret, the provider sign-ins Bub runs on, APNs, webhooks, the
   firing of routines, the paired devices. Other machines ask the home over the signed owner link (Phase 2: the persistent hub-to-hub socket). The vault
   never leaves the home.
2. **Copied from the home, read-only elsewhere (a replica):** Bub's conversation and the bots' threads (shared lines through `feed`/`outbox`/`farstore`),
   Bub's memory, persona and routine definitions (the `uber.rs` ops, once `uber.sync` is ported), told state, and the project registry (D7). Every
   machine draws Bub from its own replica: history paints at once and stays readable with the home off; writes go to the one Bub.
3. **Shared settings, from an allowlist:** theme, language, quiet hours, notification settings, default models, and project pins, icons and groups
   (keyed by the project key, `docs/ALWAYS-ON.md` section 5). A change made anywhere goes to the home, which commits it and sends it out; a change
   made while the home is away is queued with its time, and the later of two changes to one key wins. Everything not on the list stays local:
   folders and paths, KiCad pane state, local builds, window places.

A pure live proxy would leave every other machine blank while the home sleeps; full replication would copy the vault and allow two Bubs. The split keeps
one actor and one secret store while every screen paints from local data.

### 9.3 Clients stay dumb

GPUI, iOS, Android and the web draw the home from hub data only. The hub a client is connected to answers, from its replica:

```
home: {name, online, awaySince?, queuedCount?, canTakeOver}
```

in `hello` (data/1), the native sidebar's `shown` (`?view=1`) and a `home` push on the `lists` subscription when it changes. Every client renders the
same row, "Home (<name>) is away since HH:MM · N queued", Bub's chat and memory from the replica (0 ms cached paint), and Settings → Home machine
(Move here, Take over here) from the same object. No client decides anything about the home.

### 9.4 When the home is offline: the replica, a queue, no automatic failover

- Every machine still shows Bub's chat and memory from its replica, with the row above.
- Messages, settings changes and launches queue in the existing outbox (backoff, gap fill) and go when the home is back, as messages already wait
  during a move.
- **Take over here** (`bots.uber_home`, the lease one term on) is the person's choice, offered when the home has been away a while (`canTakeOver`). On
  the new holder, tools that need a secret fail with a clear message until the vault is restored. The old home, back, sees the higher term, steps
  down, sends what it had not sent and stops firing routines (the exchange designed in `docs/BOAT-HUB.md`).
- Not automatic: during a network split two Bubs would fire routines twice, let memory diverge and answer one message twice.

### 9.5 Moving the home: `home.move`, plus two things

- Kept as it is: copy, check, one switch, retire, undo on a failed check; Bub's chat stays open and a message sent during the move is held and delivered
  at the new home.
- **The lease term is the switch:** the move commits by taking the lease one term on, so a crash part-way through leaves exactly one home, the holder of
  the highest term.
- **A home lost for good:** a replica can be promoted from what it already holds (kind 2). The vault cannot come back that way unless the person chose
  an encrypted backup with a recovery code (opt-in).

### 9.6 Order of work

1. Port `uber.sync`: the op exchange, the holder's beat, takeover. The missing link.
2. The shared-settings allowlist over the same exchange.
3. Streamed text over the link (Phase 2's persistent hub-to-hub socket); until then Bub's replies show on other machines when they are complete.
4. The `home` object (9.3) and the away row and queue counts on every client.
5. Take over here, and the optional vault backup.

Byte budgets (section 5.2) hold: Bub's chat on a non-home machine is a local replica read (0 B on open) plus the link's shared lines.

### 9.7 The person's decisions (2026-11-20 & 2026-11-21)

1. **Home offline:** other machines go read-only (the replica) and queue what is sent; no takeover, no automatic failover. (`canTakeOver` and
   *Take over here* in 9.3–9.6 are not built.)
2. **Where the home runs is explicit:** `home.kind` is `local` | `peer` | `boat`, so a hosted always-on Boat slots in later and self-hosting stays supported.
3. **Moving the home is a manual button** in Settings, "Make this machine the home", with handover: `home.move {to:"back"}` (net/homemove.rs). Not automatic.
4. **Shared-settings allowlist (approved 2026-11-21):** `theme`, `language`, `quiet hours`, `notifications`, `default models`, and `project pins/icons/groups`. Machine-local folders/paths, ports, KiCad pane state, builds, and secrets stay local. (Encrypted vault backup remains undecided / opt-in later.)

The wire shape is docs/PHONE-DATA.md, The home: `{kind, id, name, online, awaySince?, queuedCount, canMoveHere, moving?}` in `hello`, `k:"home"` and
`?view=1`'s `shown.home`.

### 9.8 Phases

- **Home P1 (hub + clients) — DONE (`d359007616`, 39/39 two-Boat HTTPS rehearsal):** `uber.sync` (op exchange, holder's beat, lease term as move switch), proxy-aware presence (`502`/`503`/`504`), `home` object and pushes, queued sends marked `queued`, "Make this machine the home" over `home.move {to:"back"}`, and all four clients drawing `home`.
- **Home P2 (hub) — IN PROGRESS:** shared-settings allowlist over the signed owner link (last-write-wins by timestamp, queued while home is away); persistent hub-to-hub binary WebSocket (`/far/ws`, replacing `curl` + `fsync` and `viewer.pull` long-poll, carrying live streamed Bub/agent text between machines).
- **Phase 2 (hub + clients) — IN PROGRESS:** immutable `/blob/<sha256>` replacing base64-in-JSON attachments/images; persistent content-addressed 2D/3D viewer caches (`keptChunks` / `keptParts`); Remote KiCad access (§10).

---

## 10. Remote KiCad Access (Local KiCad Wired to Remote Project Files)

> Status: **Approved 2026-11-21 — built alongside Phase 2.**
> Decision: **No GUI framebuffer streaming or X11/Wayland/Win32 display bridging.** Instead, wire the user's **local native KiCad** (embedded in GPUI or standalone) directly to a **local synced working copy** of the remote project's design files, backed by document locking, content-addressed blob transfer, and optimistic save-back to the remote canonical copy.

### 10.1 Why Local-KiCad-on-Synced-Files Beats GUI Bridging

1. **Full native speed (120 FPS, native HiDPI, native shortcuts, zero input lag):** PCB routing and schematic capture require sub-frame pointer responsiveness; streaming remote X11/Wayland frames over WAN/Tailscale adds 30–150 ms of round-trip lag on every drag and zoom.
2. **Reuses Backplane's existing KiCad stack:** GPUI's embedded KiCad pane (`native/gpui/src/viewers/kicad_pane.rs`), `kicad/embed.rs`, `kicad/watch.rs`, `kicad/canonical.rs` (`is_design`), and `agents/design.rs` locks already manage local KiCad sessions and canonical design files.
3. **Tiny incremental wire transfers:** KiCad design files (`.kicad_pcb`, `.kicad_sch`, `.kicad_pro`, `.kicad_dru`, project-local symbol/footprint/3D libs) compress 6–10x and are content-addressed by SHA-256 (`/blob/<sha256>` + `/far/ws`). Opening a project only transfers files whose hash differs from the local cache; saving a board only pushes the changed file(s).

### 10.2 Architecture & Data Flow

```mermaid
flowchart LR
    subgraph Local["Local Machine (GPUI + Local Hub)"]
        K["Local Native KiCad\n(embedded or standalone)"]
        Cache["Synced Working Copy\n<home>/far-kicad/<link>/<proj>/"]
        Watch["Save Watcher + Conflict Guard\n(baseSha256 per file)"]
        K <-->|"native local fs (0 ms)"| Cache
        Cache <--> Watch
    end

    subgraph Remote["Remote Owning Machine (Hub B)"]
        Canon["Canonical Project Files\n(main checkout, is_design)"]
        Lock["Document Lock\n(agents/design.rs)"]
        Agents["Agents & Remote Watchers"]
        Canon <--> Lock
        Canon <--> Agents
    end

    Watch <-->|"Signed /far/ws + /blob/<sha256>\nkicad.manifest · kicad.blob · kicad.push · lock_acquire"| Canon
```

### 10.3 Sync Scope, Locking, Save-Back, and Conflict Handling

1. **Synced file set (`canonical::is_design`):** `.kicad_pro`, `.kicad_pcb`, `.kicad_sch` (including referenced hierarchical sheets), `.kicad_dru`, `.kicad_sym`, `.kicad_mod`, `sym-lib-table`, `fp-lib-table`, project-local `.pretty/` footprints, project-local 3D models (`.step`/`.stp`/`.wrl`/`.glb`), and `.backplane.json`. Build/git/temporary files (`.git/`, `target/`, `*.lck`, `*-backups/`) are never synced.
2. **Pull / manifest sync (`kicad.manifest` + `kicad.blob`):**
   - Before opening a remote project in local KiCad, the local hub asks the remote owning hub for `kicad.manifest {project}` → `[{rel, sha256, bytes, mtime}]`.
   - Only files whose `sha256` is missing or different in `<home>/far-kicad/<link>/<project>/` are fetched (by hash over `/far/ws` or `/blob/<sha256>`), then written atomically and recorded as each file's `baseSha256`.
   - Files up to 64 KB come many in one answer (`kicad.blobs`, `solidcraft.blobs`; up to 256 KB each). Larger ones, and all files of an owner that does not know that request, come alone. While it takes longer than 2 s the pane says how many files are here.
3. **Locking (`lock_acquire` / `lock_release`):**
   - Opening for edit acquires the remote project's board/schematic lock on the owning hub (preventing concurrent agent `kicad_edit` writes while the person edits).
   - If another writer already holds the lock, the local copy opens read-only with a clear notice naming the lock holder (matching local Backplane behavior).
   - Closing the local KiCad session releases the remote lock cleanly (and remote locks time out / clean up if the link drops).
4. **Live save-back (`kicad.push`):**
   - The local hub watches the synced working copy for saves (skipping transient KiCad `.lck` / temp files, respecting `savegate.rs`).
   - On save, it pushes `{project, files: [{rel, baseSha256, sha256, bytes}]}` to the remote owning hub over `/far/ws`.
   - Many changed files go in several requests (at most 64 files and 180 KB each): libraries and models first, the design documents of a save last and together. Files up to 32 KB are in the request, larger ones are staged first. What a request brought over is recorded at once; if a later one fails, the error names files that did not go, and the next save-back sends only those.
   - The owning hub verifies `baseSha256` against the current canonical file on disk, writes atomically under the design lock, updates `baseSha256`, and triggers its normal post-save hooks (viewers refresh, `main` commit).
5. **Conflict handling (never silent clobber):**
   - If the remote canonical file's current hash differs from `baseSha256` (e.g., an agent or local user edited on the remote machine while offline), `kicad.push` returns `{ok: false, conflict: [{rel, remoteSha256, baseSha256}]}`.
   - The local hub pauses auto-push for the conflicted file(s) and surfaces two explicit choices: **Reload remote copy** (re-sync from remote) or **Save as labelled copy** (push to an explicit labelled copy on `main`, never silently overwriting the canonical file).
6. **Viewing vs Editing:**
   - **Viewing** (Board / Schematic / 3D / Gerbers in the Backplane viewer rail) continues to work without needing KiCad installed locally, accelerated by Phase 2's persistent `/far/ws` binary stream and content-addressed `keptChunks` / `keptParts` caches.
   - **Editing** ("Edit in KiCad" on a remote project) runs the sync → lock → local KiCad → live save-back loop above.

### 10.4 Remote KiCad Phases

- **RK1 (Hub sync engine + lock + save-back):** `kicad.manifest`, `kicad.blob`, `kicad.push` signed owner-link RPCs; `<home>/far-kicad/<link>/<project>/` sync + watcher + `baseSha256` conflict guard + remote `lock_acquire`/`lock_release`; unit & two-hub tests.
- **RK2 (Local KiCad wiring):** Wire `kicad/open.rs` and `kicad/embed.rs` so opening/editing a remote project transparently syncs, acquires lock, launches local KiCad on the synced folder, and reflects sync/conflict status in the existing KiCad pane info.
