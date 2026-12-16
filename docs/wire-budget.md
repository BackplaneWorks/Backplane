# Remote transport byte accounting

The frozen comparison starts at 0391ecf8c8a34b1e31bbe2f238e8234ef1d24e67.
Commit 0124be06b00adbcdd62f8ebb805c01f9611a4ab4 introduced the original
replays. Run `python3 scripts/wire-budget.py` in this worktree. The command
runs both Rust replays or takes two saved logs, host first. It checks the
original byte counts, accounting identities, integer gates and passing test
markers before reporting a result. Only display values are rounded.

## Measured results

### Table 1 — Frozen replay

| Workload | B₀ | B₁ | Reduction | Factor | 10× |
| --- | ---: | ---: | ---: | ---: | --- |
| cold | 30143 | 2648 | 91.2152% | 11.3833× | pass |
| idle | 166718 | 1833 | 98.9005% | 90.9536× | pass |
| active | 189195 | 11054 | 94.1574% | 17.1155× | pass |
| reads | 43924 | 3632 | 91.7312% | 12.0936× | pass |
| transfer | 217143 | 44299 | 79.5992% | 4.9018× | below 10× (cold data) |
| clients | 10028 | 4589 | 54.2381% | 2.1852× | below 10× (cold data) |
| http | 11128 | 958 | 91.3911% | 11.6159× | pass |
| desktop | 71055 | 1788 | 97.4836% | 39.7399× | pass |
| five peers | 647123 | 63466 | 90.1926% | 10.1964× | pass |
| all eight | 739334 | 70801 | 90.4237% | 10.4424× | pass |

| Workload | B₀ frames / HTTP / WS headers / WS payload | B₁ same units |
| --- | --- | --- |
| cold | 12 / 457 / 54 / 29632 | 12 / 457 / 54 / 2137 |
| idle | 544 / 2530 / 2984 / 161204 | 156 / 0 / 624 / 1209 |
| active | 2624 / 0 / 6400 / 182795 | 832 / 0 / 2440 / 8614 |
| reads | 144 / 0 / 816 / 43108 | 144 / 0 / 582 / 3050 |
| transfer | 20 / 457 / 100 / 216586 | 20 / 457 / 94 / 43748 |
| clients | 69 / 0 / 274 / 9754 | 69 / 0 / 274 / 4315 |
| http | 0 / 11128 / 0 / 0 | 0 / 958 / 0 / 0 |
| desktop | 120 / 0 / 960 / 70095 | 120 / 0 / 722 / 1066 |

| Cold input | Original | zlib -9 | LZMA -9 (xz) |
| --- | ---: | ---: | ---: |
| board | 158878 | 34960 | 27856 |
| PNG | 11587 | 10180 | 10184 |
| views | 42890 | 4423 | 4084 |

Reference codecs are empirical comparisons. Neither proves an entropy lower bound.

### Table 2 — Residual after equal cold xz reference deductions

| Workload | B₀ | B₁ | Reduction | Factor | 10× |
| --- | ---: | ---: | ---: | ---: | --- |
| cold | 30143 | 2648 | 91.2152% | 11.3833× | pass |
| idle | 166718 | 1833 | 98.9005% | 90.9536× | pass |
| active | 189195 | 11054 | 94.1574% | 17.1155× | pass |
| reads | 43924 | 3632 | 91.7312% | 12.0936× | pass |
| transfer | 179103 | 6259 | 96.5054% | 28.6153× | pass |
| clients | 5944 | 505 | 91.5040% | 11.7703× | pass |
| http | 11128 | 958 | 91.3911% | 11.6159× | pass |
| desktop | 71055 | 1788 | 97.4836% | 39.7399× | pass |
| total | 697210 | 28677 | 95.8869% | 24.3125× | pass |

### Table 2 supplement — No credit against other client traffic

| Workload | B₀ | B₁ | Reduction | Factor | 10× |
| --- | ---: | ---: | ---: | ---: | --- |
| view replies (wire) | 4421 | 3312 | 25.0848% | 1.3348× | below 10× |
| browser JSON (wire) | 5607 | 1277 | 77.2249% | 4.3908× | below 10× |
| view replies (raw JSON comparison) | 42890 | 3312 | 92.2779% | 12.9499× | pass |
| browser (raw JSON comparison) | 134419 | 1277 | 99.0500% | 105.2616× | pass |
| clients (equal capped deduction) | 6716 | 1277 | 80.9857% | 5.2592× | below 10× |
| total (equal capped deduction) | 697982 | 29449 | 95.7808% | 23.7014× | pass |
| clients (independent clamp) | 5944 | 1277 | 78.5162% | 4.6547× | below 10× |
| total (independent clamp) | 697210 | 29449 | 95.7762% | 23.6752× | pass |

Equal deductions use 3312 B on each side. Independent clamping uses max(0, view bytes − 4084) on each side. Browser bytes are counted in full.
The optimized view stream beats the xz reference by 772 B. The 32 masked requests require at least 192 B of headers.

### Table 3 — Diverse traffic and warm edit

| Workload | B₀ | B₁ | Reduction | Factor | 10× |
| --- | ---: | ---: | ---: | ---: | --- |
| cold_diverse | 108939 | 60460 | 44.5011% | 1.8018× | below 10× |
| active_diverse | 196876 | 37831 | 80.7844% | 5.2041× | below 10× |
| reads_diverse | 199478 | 12681 | 93.6429% | 15.7305× | pass |
| transfer_warm_edit | 205940 | 1447 | 99.2974% | 142.3220× | pass |

The first three diverse replays contain new prose. The warm edit has a known base.
All four use complete frame sizes with no reference deductions.

Committed event JSON in raw / LZMA-9 bytes for cold_diverse 320560 / 61840 and active_diverse 42112 / 7560.

The separate idle_3600 replay measures 1001583 → 10102 B (98.9914%, 99.1470×).
Frames / HTTP / WS headers / WS payload are 3264 / 15180 / 17904 / 968499 → 988 / 0 / 3956 / 6146.

| Activity | B₀ frames / headers / payload | B₁ same units |
| --- | --- | --- |
| active ack | 192 / 1152 / 17472 | 192 / 1152 / 696 |
| active end | 32 / 64 / 1216 | 32 / 64 / 170 |
| active event | 160 / 640 / 42208 | 160 / 320 / 1705 |
| active live | 2208 / 4416 / 109024 | 416 / 832 / 4751 |
| active message | 32 / 128 / 12875 | 32 / 72 / 1292 |
| active_diverse ack | 192 / 1152 / 17472 | 192 / 1152 / 696 |
| active_diverse end | 32 / 64 / 1216 | 32 / 64 / 200 |
| active_diverse event | 160 / 640 / 42208 | 160 / 320 / 2785 |
| active_diverse live | 2300 / 4604 / 115152 | 1719 / 3438 / 20477 |
| active_diverse message | 32 / 128 / 14240 | 32 / 128 / 8571 |

```text
Baseline
stage board including RPCs 159324 bytes
stage PNG including RPCs 11747 bytes
board readback 44459 bytes
reconnect and catch-up 1613 bytes
raw client requests 1718, replies 132701
view replies 4421 bytes, JSON requests 1910 bytes, JSON replies 3697 bytes
active_diverse streaming pass 0 incl tool events 44179
active_diverse streaming pass 1 incl tool events 44130
active_diverse streaming pass 2 incl tool events 44646
active_diverse streaming pass 3 incl tool events 45169
Optimized
stage board including RPCs 30976 bytes
stage PNG including RPCs 11665 bytes
board readback 359 bytes
reconnect and catch-up 1299 bytes
raw client requests 1718, replies 132701
view replies 3312 bytes, JSON requests 431 bytes, JSON replies 846 bytes
active_diverse streaming pass 0 incl tool events 8122
active_diverse streaming pass 1 incl tool events 7565
active_diverse streaming pass 2 incl tool events 6340
active_diverse streaming pass 3 incl tool events 6533
```

Aggregate headroom 3132 B, peer headroom 1246 B

### Interpreting the residuals

The reference rows compress each tracked file independently. The five
view replies use compact JSON in fixture order with ASCII escapes, joined
without separators. This representation measures 42,890 bytes. The live
view path actually encodes CBOR. The browser source JSON contributes
1,718 bytes of requests and 132,701 bytes of replies. The combined JSON
comparison totals 177,309 bytes. The legacy client wire row already uses
DEFLATE on replies. Each residual subtracts the same xz
reference once on both sides. The gate uses 10 × residual after ≤ residual
before. The reference is a reproducible convention. A measured compressed
length gives an upper bound on how short one encoding can be and cannot
prove a minimum size. No new crate is used.

In particular the optimized view stream is 3,312 bytes, 772 bytes below
the 4,084-byte JSON reference. The client residual of 505 bytes includes
that credit. The actual browser requests and replies cost 1,277 bytes
together, down from 5,607 (77.2249%). The uplink alone fell from 1,910
to 431 bytes. At one request per masked frame, even 32 empty requests
cost 32 × 6 = 192 bytes of framing, above a 191-byte 10× budget.

The supplement removes the 772-byte credit in two ways. Deducting
min(4,084, 4,421, 3,312) = 3,312 on both sides leaves 1,109 → 0 bytes
for views and 6,716 → 1,277 bytes for clients. Applying max(0, B − 4,084)
to each view subtotal independently leaves 337 → 0 for views and
5,944 → 1,277 for clients. The transfer inputs exceed their respective
reference sizes in both passes. Neither client diagnostic changes the
original Table 2 gate.

The frozen active and reads rows pass the 10× test but exceed the narrower
5,000 and 2,000 byte goals. Active spends 2,440 bytes on WebSocket framing.
For its current 640 server and 192 client frames even a tag, one mode byte
and a LEB128 serial per frame cost 2 × 832 + 832 + (640 − 128) + (192 − 128)
= 3,072 more bytes. That envelope alone costs 5,512 bytes. Reaching 5,000
would require changing framing or coalescing across additional boundaries.
Reads retain 144 individual frames, 582 header bytes and 3,050 payload bytes.
Each remote read still executes and checks access. Transport compression
never treats identical parameters as evidence of an unchanged answer.

The diverse replay uses disjoint word spans from the tracked bots, parity,
remote architecture and KiCad real-use documents. It checks uniqueness of
the project and thread titles and initial messages. The active workload has
eight distinct texts per pass with independent progress. Passes 0 and 1
flush each token, then passes 2 and 3 flush small mixed groups. Tool
activity and final messages still carry separate feed acknowledgements.
The reads start from different prose and append 24 variable-length posts.
The warm transfer starts with a duplicate of the original staged board,
then checks and stages a twenty-line metadata edit, repeats that upload and
reads it back. Both sides count the same preflight calls. The baseline
sends the edited bytes in full. These four samples never enter Table 1.
New prose has no agreed prior copy in the diverse cold and streaming
cases. The diverse references concatenate compact UTF-8 JSON for each
committed event once in feed order. They exclude live previews, ACKs
and transport envelopes. The Python harness compresses each such stream
with xz preset 9. No reference credit is assigned to Table 3. In the
edited transfer both hubs already have the exact original file.

## Scope

The unit is one byte of bidirectional application traffic. The host replay
uses the pinned Tungstenite client and server handshake serializers and frame
writer, including the length extensions, control frames and four-byte client
masks. The desktop test uses the masked frame length from its own Tungstenite
version. The signed HTTP request fixture uses the HTTP/1.1 header layout of
curl 8.18.0, the hub's signature helper and the real HTTP response writer.
HTTP counts include bodies. These tests run in memory. They do not observe the
OS network interface, TLS records, TCP/IP, proxy encapsulation, packet
retransmissions or connection teardown.

The seven frozen host samples and one desktop sample have equal multiplicity. Sum
bytes first, then divide. Each sample starts with empty transport dictionaries.
Only cold sync and the reconnect in transfer include a socket upgrade. Other
samples measure traffic on established connections. Arbitrary API traffic,
failed auth, gateway retries, real user logs and a live multi-device session
are outside these measurements.

| Sample | Fixed input |
| --- | --- |
| Cold | Signed upgrade, two peer hellos with empty model strings, initial ping/pong, both sync directions and acknowledgements. One side has 96 projects and 576 threads with an initial user message and a settle event each. The other has an empty log. |
| Idle | Ten minutes on an established link with 34 settings, 96 projects and 576 threads. Both ends run the polling decisions described below. |
| Active | Four passes across eight threads. A fixed review message is split on word boundaries. A tick makes one fragment per thread ready. Tool activity every 16 fragments and each committed message travel through a feed page and ACK. Queued live fragments may share a frame within one tick. |
| Reads | 24 rounds of a growing thread transcript, a 64-row plane, and one room post. Every RPC has a fresh ID and nonce. |
| Transfer | Stage the tracked ecc83-pp board and a 512-pixel PNG, read back the board through files.get, reconnect from sequence 1824 and receive 12 renames. The staged bytes are resident during the read. |
| Client replies and JSON requests | The five tracked view delta replies in test/fixtures/delta_frames.json and 32 synthetic JSON thread.open requests with ten entries each. CBOR and JSON have separate persistent raw DEFLATE streams. |
| HTTP | One signed /far/log POST for 96 project events on a link without a WebSocket. |
| Desktop requests | 120 view.update requests, changing revision and token on every call and extending the draft every third call. |

Synthetic text and IDs are repetitive. The test establishes ratios for these
fixtures only. It does not establish any particular distribution of traffic in
use. The idle replay excludes the five-minute mirror pull, the reverse tunnel,
optional home polling and changes in reachability. The transfer sample assumes
successful delivery and one reconnect. Replay asserts each decoded peer frame
in order, ignoring only the negotiated compression bit in the feed header.
Separate tests cover sequence gaps, duplicate references, partial input,
malformed lengths, eviction and real two-hub dispatch. A sequence-gap test
injects missing or duplicated application frames, without simulating TCP
retransmission. Existing best-effort live broadcasts can still lag or fill
a sender queue. These tests do not establish losslessness under overload,
compatibility on physical phones or a bandwidth guarantee across relays.

## Transport audit

| Producer or consumer | Bytes and negotiation |
| --- | --- |
| net/peerws.rs | Signed upgrade and ordinary hello before negotiation. Two Ping timers at 25 seconds and automatic Pongs remain in both samples. |
| net/feed.rs, outbox, farsync, farprefetch, farstore | The feed already filters shared events and uses epoch and sequence cursors. A v2 delta carries its tag, flags, two 64-bit cursors, a 16-bit epoch length, epoch and optional deflated JSON items. The packed body uses relative event numbers and CBOR field tags. FarStore still owns durable ordering, gap detection and idempotency. The 300-second safety pull remains. |
| net/far.rs, farsend, rpc, bots/far, agents/far | The signed session carries distinct RPC ids and nonces. Thread and plane reads use reversible transport patches, so the remote method still executes every time. |
| net/settings_sync, bots/ubsync, net/registry, mirror, machines | The live socket owns acknowledged digests and the last mesh response. See the idle rules below. |
| net/farview, farwatch, opsync, peerws | Legacy viewer payloads have a tag and 64-bit subscription. Ops have a stream ID and flags. Exec has a channel and sequence. The outer packer can reuse these bytes. Existing compressed ops bypass recompression. The old viewer.pull path remains available. |
| net/farblob, farblob_cache, farfiles | 57-byte staging header or binary RPC with a 15-byte header, metadata and optional raw DEFLATE. An edit can reference an existing staged SHA on the same link. |
| net/botnet, peerhttp, peerrpc, peering | A direct signed POST to /far/log, /far/push or /far/rpc offers bp-rows1 and gzip. Only successful JSON answers that shrink including added headers use them. The 1 MiB decoded limit remains. Pairing and discovery have their original credential and header formats. |
| net/alwayson/tunnel, enterprise_hub, webtransport, webingress | The reverse HTTP poll and relay envelopes are unchanged. A transparent relay forwarding /far/ws carries whatever the endpoints negotiate. Browser ingress keeps its own allowlist and data/1 JSON protocol. No separate deployment or live Enterprise measurement was made. |
| wire, cbor, delta, GPUI hub and hubs | View deltas already have cursors. Desktop revision 2 adds CBOR view keys and request prediction after negotiation. Each remote hub owns separate codec state. |
| data, web/src/ws.ts, iOS and Android DataClient | The JSON WebSocket advertises an optional in-band patch format. Existing JSON, CBOR and mobile clients keep their current codecs until explicitly opting in. |

The protocol references for this revision are [Phone data](PHONE-DATA.md),
[Remote architecture](remote-architecture.md) and [Bots](bots.md). The named
INTERMACHINE_BOTS_SPEC.md is absent from this revision.


## Socket lifetime and idle rules

The first hello uses the legacy JSON encoding before publishing the handle.
Only a compatible v2 hello offering pack1.2 on this socket enables the new
format. An absent feature, including the earlier experimental pack1 alone,
leaves v1/v2 intact. No credential, signed body, replay key, permission
check or persistent event changes. See [Phone data](PHONE-DATA.md) for
desktop up=1 with upv=2 and an exact vocabulary identifier and in-band JSON patch/1 on the unchanged ingress URLs.

The idle trace starts with successfully acknowledged application state in
both directions. Neither compressor nor byte dictionary is primed. The
production Poll and Plan decisions are evaluated at their due times.
A separate one-hour diagnostic repeats the same decisions on a new trace,
including four project and mesh refreshes at 900-second intervals.
Address checks run on discovery passes every 120 seconds. A 900-second
expiry first triggers renewal at 960 seconds, then at 1,920 and 2,880.
This diagnostic checks 50 × B₁ < B₀ separately from the frozen sums.

A new socket has no acknowledgements. A later poll or invalidation
supersedes an in-flight reply. A failed or changed exchange remains due.

- A verified live socket supplies a nonempty version only for its exact
  discovery URL. The version is initialized before publishing negotiation
  with release ordering. Unknown versions and disconnected candidates use HTTP.
- Settings writes still push. Unchanged state is checked at ten minutes
  by SHA-256. A mismatch requires the full merge. Uber operations wake the
  sync task. Matching uid, machine id and version vector with no pending
  operations permit a 45-second round instead of 15 seconds. This leaves
  the independent home.state timer and 120-second default lease intact.
- On an upgraded link the project list is refreshed by registry pushes,
  including an empty list. A per-link generation prevents an earlier
  machine_list response from overriding a subsequent registry push.
  Project and thread changes wake the watcher.
  A periodic refresh also covers git-origin changes outside the event log.
  A ten-minute registry renewal includes a digest and seen time. A missing
  base requests a full replacement. An unchanged address refreshes after
  fifteen minutes. The mesh watcher announces a changed topology and
  invalidates cached candidates. Only a full bots.hello registers a
  topology for this purpose. Both mesh and project caches expire at
  fifteen minutes. The default disconnect and away handling stays active.
- Legacy timers and full requests still operate without a negotiated memo.

## Packed frames

Byte 9 precedes an unsigned LEB128 sequence, a kind and coding byte, and
an optional LEB128 RPC id. Both sequences start at zero. A gap, invalid
reference or malformed packet ends the session. The 64 most recent bodies
use at most 4 MiB in each direction. A separate pair of 255-entry tables
holds exact small records and individual fields up to 256 bytes. A symbol
always comes from an earlier packet. A group holds at most 32 adjacent
queued live messages. Every original message is reconstructed in order.

Each packet can use raw data, zlib, a reference, common prefix and suffix
edits, sparse replacements, or corrections to linear byte prediction.
A connection-long raw DEFLATE stream can encode a body or its patch.
The length low bit announces a dictionary reset after a discarded trial.
The sender strips the sync-flush trailer and the decoder restores it.
A plain v2 packet leaves the histories alone. Encoders compare byte counts
before selecting a packed message.

Feed events use the frozen 50-key and 61-word CBOR prefixes. Lowercase
SHA-256 epochs use binary bytes. An unchanged FEED epoch uses length zero.
Other lengths are biased by one. Cursors and sequence gaps survive.
Pages of 64 or more events with known keys can group values by column.
For columns of at least 128 bytes the encoder compares compressed literal
values, same-width differences and edits from the immediately preceding
value. Edits preserve a common prefix and suffix and send only the middle.
This works on encoded bytes independently of the field name. Zero runs can
precede zlib. Unknown keys use row encoding and unrepresentable values
fall back to v2.

Signed direct POSTs offer bp-rows1 and gzip. A bp-rows1 reply carries the
five-byte marker ff 42 50 52 31, transformed length in unsigned LEB128
and the zlib stream. The HTTP decoder enforces 1 MiB before inflation and
during row expansion. Without an offer the original JSON travels unchanged.

Recognized compressed upload formats such as PNG, JPEG, ZIP and MP4
bypass the peer packer. Other large uploads and negotiated binary replies
use best compression. Canonical UUIDs in UTF-8 files may travel as 16-byte
literals outside the compressed text. A successful UUID transform skips
the second compression pass over the original file. The reversible
placeholder ff cannot occur in UTF-8. For warm edits, stage.delta copies runs from a verified base
on the same owner link or inserts literal bytes. The owner bounds both
the output and offsets, verifies the final SHA and stages the reconstructed
bytes. Missing bases and failures fall back to a normal upload. Completion
or a positive stage.has makes a hash eligible for files.get. The last four
offers are weak cache references. A request pins the bytes it offers.
The owner still reads the authorized file and checks its full hash.
A changed file or an evicted offer returns bytes as usual.

A universal tenfold lossless guarantee for cold transfers is impossible.
There are 256^n possible n-byte inputs. For n greater than zero the number of
outputs of at most floor(n/10) bytes is the sum of 256^k from zero through
floor(n/10), strictly smaller than 256^n. A decoder with no prior content
cannot distinguish every input under that limit. An unchanged legacy
connection can also have a ratio of one. Measured misses still count in the
total.

## Verification

The loopback tests use temporary hubs. The signed curl test checks body
equality for both content codings and checks HTTP headers with and without
the offer. Separate decoder tests reject truncated or oversized encodings.
The two-hub peer test verifies that a 96-event table plus eight updates
arrives at sequence 104 and checks for an actual continuation block. It
also exercises a setting.set, an UberOp, a new mesh candidate and two
registry pushes racing a held machine_list response. The blob test
exercises successful and duplicate stages, a warm edit, a file change
and eviction. Scripted WebSocket peers alternate legacy and upgraded
connections and inject bad references, gaps and truncation. The data/1
socket tests reconnect with and without the browser opt-in. Mobile devices
and a deployed Enterprise relay were outside this test run.

### Iteration 3 checks

Both CBOR readers exercise the legacy and view namespaces, including
indices 64 and 256 and the unused ranges in between. The view socket
checks a real view.changed push after each greeting. A second greeting
cannot change the dictionary or reset the negotiated stream.

Rust and Bun share `test/fixtures/json_patch.json`. The Rust test reproduces
each reply byte with the production deflater and restores browser requests.
Bun reproduces the requests and decodes each Rust reply with RawInflater
on a nonzero byte offset. The fixture includes literal, sparse and linear
blocks, all three compressed script modes, a 262,157-byte request sent
as plain text and its successor. An intentionally invalid 513-byte script
is rejected by the inflater at its 512-byte limit.

The iteration 3 checks used the worktree's own `scripts/cargo-q` directly
with local scheduling. A restart interrupted the initial host run in the
queue and the Windows run while waiting for GPUI. Neither process left
a final exit code. The table records the completed replacements. The
two-log invocation used temporary replay output. The no-argument command
regenerates all three tables from a clean worktree.

| Command | Exit | Result |
| --- | ---: | --- |
| `cd native/gpui && ../../scripts/cargo-q test --offline --bin backplane-gpui wire:: -- --nocapture` | 0 | 9 passed, 0 ignored |
| `cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub -- wire_budget peerpack view_uplink json_patch negotiated_indices --nocapture` | 0 | 20 passed during vector generation |
| `python3 scripts/wire-budget.py .backplane/wire3/host_probe.log .backplane/wire3/gpwire.log` | 0 | Identical tables to the full replay |
| `cd web && bun build.ts` | 0 | Bundle regenerated |
| `cd web && bun test` | 0 | 395 passed |
| `cd web && bunx --package typescript@7.0.2 tsc --noEmit -p .` | 0 | Type check passed |
| `cd web && bun build.ts --check` | 0 | Bundle current |
| `bash scripts/i18n-gate.sh` | 0 | 6,384 keys |
| `cd native/host && ../../scripts/cargo-q test --offline -- --test-threads=6` | 0 | 5,820 passed, 61 ignored |
| `cd native/gpui && ../../scripts/cargo-q test --offline` | 0 | 1,512 passed, 9 ignored |
| `scripts/windows-check.sh all` | 0 | Linux cross-check |
| `python3 scripts/wire-budget.py` | 0 | All required gates passed |
| `git diff --cached --check` | 0 | Clean |
| `git diff 0391ecf8c8 --check` | 0 | Clean |

### Iteration 2 ledger

The ledger records exit codes in run order for each command in iteration 2.
Paths are relative to the worktree root. Builds used local slots with
`BP_NO_BOAT=1`. For queued jobs a blocking flock on the shared cargo-q slot
file held the slot across the command. Two queued filters stopped
before compilation and ran together in the combined host check.

| Command | Exit codes |
| --- | --- |
| `cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub -- wire_budget peerpack view_uplink --nocapture --test-threads=1` | 101, 0 |
| `cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub -- wire_budget peerpack view_uplink quiet:: --nocapture --test-threads=1` | 143 |
| `cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub -- signed_curl json_patch blob_delta peerpack_reconnect two_hubs_exchange_rpc two_hub_binary_blob --nocapture --test-threads=1` | 143 |
| `cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub -- wire_budget peerpack view_uplink json_patch quiet:: blob_delta two_hubs_exchange_rpc two_hub_binary_blob signed_curl --nocapture --test-threads=1` | 0, 0 |
| `cd native/gpui && ../../scripts/cargo-q test --offline --bin backplane-gpui wire:: -- --nocapture` | 0 |
| `cd native/host && ../../scripts/cargo-q test --offline -- --test-threads=6` | 0 |
| `cd native/gpui && ../../scripts/cargo-q test --offline` | 0, 0, 0 |
| `cd web && bun build.ts` | 0, 0, 0 |
| `cd web && bun test` | 0, 0, 0, 0 |
| `cd web && bunx --package typescript@7.0.2 tsc --noEmit -p .` | 1, 0, 0, 0 |
| `cd web && bun build.ts --check` | 1, 0, 0, 0 |
| `bash scripts/i18n-gate.sh` | 0, 0, 0 |
| `scripts/windows-check.sh all` | 0, 0, 0 |
| `python3 scripts/wire-budget.py` | 0, 0 |
| `git diff --check` | 0 |

The initial Rust compile failed on a borrow lifetime in the stream reader.
The web type check required an ArrayBuffer-backed request and a test in
the test directory. Regenerating the bundle updated the stale manifest.

The iteration 2 host run passed 5,817 tests across 14 test reports with 61
ignored. GPUI passed 1,510 with 9 ignored. Bun passed 393. The i18n check
covered 6,384 keys. The Windows check compiled all targets on Linux.
Both full budget runs produced identical rows in all three tables.
