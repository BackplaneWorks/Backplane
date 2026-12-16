# Remote transport byte accounting

The measured implementation is `10d4d0602f924c67139ad07f39e632f6512b11b3`.
The comparison starts at `0391ecf8c8a34b1e31bbe2f238e8234ef1d24e67`. Commit
`0124be06b00adbcdd62f8ebb805c01f9611a4ab4` adds the replays before changing the
transport. The current host test runs both codecs on the same input, omitting
the new feature word from the old hello and machine lists. The GPUI test runs
both request encoders on the same CBOR bytes. These two tests enforce regression
limits. The separate `scripts/wire-budget.py` command runs them and fails if
any sample or the sum fails the stricter integer comparison `10 * B1 <= B0`.
It also accepts a pair of saved test logs in host, desktop order.

```sh
(cd native/host && ../../scripts/cargo-q test --offline --bin backplane-hub wire_budget -- --nocapture)
(cd native/gpui && ../../scripts/cargo-q test --offline --bin backplane-gpui view_update_wire_budget -- --nocapture)
```

The full host run includes the two-hub RPC, live delta, blob invalidation and reconnect tests. A
duplex WebSocket test replaces a negotiated peer with a legacy hello on
the same link, then reconnects to an upgraded peer. The test checks the
wire tag of a live message after each exchange and disconnects on an
unexpected sequence or an unnegotiated tag.

## Measured result

The eight samples saved 636,235 application bytes. The total misses the
10× limit of 73,933 bytes by 29,166 bytes. The five requested paired-machine
profiles alone used 647,123 bytes before and 86,013 after, a reduction of
86.7084% or 7.5235×. The three extra samples count once each in the total.
Ratios below use the exact integers and are rounded to four decimal places.

| Workload | Baseline bytes | Optimized bytes | Reduction | Factor | 10× |
| --- | ---: | ---: | ---: | ---: | --- |
| Cold | 30,143 | 2,981 | 90.1105% | 10.1117× | pass |
| Idle | 166,718 | 16,431 | 90.1444% | 10.1466× | pass |
| Active | 189,195 | 13,056 | 93.0992% | 14.4910× | pass |
| Reads and room posts | 43,924 | 3,605 | 91.7926% | 12.1842× | pass |
| Transfer and reconnect | 217,143 | 49,940 | 77.0013% | 4.3481× | miss |
| Client replies and JSON requests | 10,028 | 10,028 | 0.0000% | 1.0000× | miss |
| Signed HTTP | 11,128 | 958 | 91.3911% | 11.6159× | pass |
| Desktop requests | 71,055 | 6,100 | 91.4151% | 11.6484× | pass |
| **Aggregate** | **739,334** | **103,099** | **86.0552%** | **7.1711×** | **miss** |

### Framing ledger

Each pair is baseline → optimized. HTTP includes complete application
requests and responses. WebSocket headers include client masks. Byte
columns sum to the host totals above. The desktop replay counts complete
masked frames separately.

| Host sample | WebSocket frame count | HTTP bytes | WebSocket headers | WebSocket payload |
| --- | ---: | ---: | ---: | ---: |
| Cold | 12 → 12 | 457 → 457 | 54 → 54 | 29,632 → 2,470 |
| Idle | 544 → 544 | 2,530 → 2,530 | 2,984 → 2,204 | 161,204 → 11,697 |
| Active | 2,624 → 832 | 0 → 0 | 6,400 → 2,440 | 182,795 → 10,616 |
| Reads | 144 → 144 | 0 → 0 | 816 → 586 | 43,108 → 3,019 |
| Transfer | 20 → 20 | 457 → 457 | 100 → 94 | 216,586 → 49,389 |
| Clients | 69 → 69 | 0 → 0 | 274 → 274 | 9,754 → 9,754 |
| Signed HTTP | 0 → 0 | 11,128 → 958 | 0 → 0 | 0 → 0 |

### Where the misses come from

The transfer cap is 21,714 bytes. The board upload alone exceeds it by
14,901 bytes. The replay starts with neither file present at the peer.
The verified cache reference applies only to the later readback. A first
upload cannot use that reference. The PNG already has compressed content.

| Transfer component including requests and replies | Baseline bytes | Optimized bytes |
| --- | ---: | ---: |
| Stage board | 159,324 | 36,615 |
| Stage PNG | 11,747 | 11,665 |
| Board readback | 44,459 | 359 |
| Reconnect and catch-up | 1,613 | 1,301 |
| Total | 217,143 | 49,940 |

The client cap is 1,002 bytes. Both variants send 4,421 bytes of compressed
view replies, 1,910 bytes of plain JSON requests and 3,697 bytes of compressed
JSON replies. The existing raw DEFLATE streams and request formats on those
paths stay unchanged. The new desktop request codec applies only to the
separate desktop uplink sample.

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

The seven host samples and one desktop sample have equal multiplicity. Sum
bytes first, then divide. Each sample starts with empty transport dictionaries.
Only cold sync and the reconnect in transfer include a socket upgrade. Other
samples measure traffic on established connections. Arbitrary API traffic,
failed auth, gateway retries, real user logs and a live multi-device session
are outside these measurements.

| Sample | Fixed input |
| --- | --- |
| Cold | Signed upgrade, two peer hellos with empty model strings, initial ping/pong, both sync directions and acknowledgements. One side has 96 projects and 576 threads with an initial user message and a settle event each. The other has an empty log. |
| Idle | Ten minutes of paired owner activity. Each end exchanges version vectors and 34 settings every 15 s, probes the mesh every 30 s, requests 96 projects every 60 s, probes HTTP every 120 s and renews its 576-thread registry and address at 600 s. Both ping every 25 s. |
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
| net/peerws.rs | Signed HTTP upgrade, ordinary peer hello, two 25-second ping timers and automatic pongs. Legacy control frames carry a tag and JSON with optional raw DEFLATE above 256 bytes. Both ends must advertise pack1 and include v2 in their protocol ranges. |
| net/feed.rs, outbox, farsync, farprefetch, farstore | The feed already filters shared events and uses epoch and sequence cursors. A v2 delta carries its tag, flags, two 64-bit cursors, a 16-bit epoch length, epoch and optional deflated JSON items. The packed body uses relative event numbers and CBOR field tags. FarStore still owns durable ordering, gap detection and idempotency. The 300-second safety pull remains. |
| net/far.rs, farsend, rpc, bots/far, agents/far | Signed owner requests and responses use the socket when connected. Each packed RPC retains its own request ID, nonce and exact inner body. The encoding never memoizes the result of executing an operation. |
| net/settings_sync, bots/ubsync, net/registry, mirror, machines | Settings snapshots, version vectors, presence probes and machine lists use the RPC path. Sparse changes, insertion patches or exact references reduce repeated data without changing timers or last-write-wins rules. |
| net/farview, farwatch, opsync, peerws | Legacy viewer payloads have a tag and 64-bit subscription. Ops have a stream ID and flags. Exec has a channel and sequence. The outer packer can reuse these bytes. Existing compressed ops bypass recompression. The old viewer.pull path remains available. |
| net/farblob, farblob_cache, farfiles | A raw upload has a 57-byte tag and header. Blob RPC has a 15-byte tag and header plus JSON metadata and an optional deflated body. Existing stage.has, ETag revalidation, content cache and on-demand reads remain. A files.get may now advertise recently uploaded content on this same socket. |
| net/botnet, peerhttp, peerrpc, peering | A direct signed POST to /far/log, /far/push or /far/rpc offers bp-rows1 and gzip. Only successful JSON answers that shrink including added headers use them. The 1 MiB decoded limit remains. Pairing and discovery have their original credential and header formats. |
| net/alwayson/tunnel, enterprise_hub, webtransport, webingress | The reverse HTTP poll and relay envelopes are unchanged. A transparent relay forwarding /far/ws carries whatever the endpoints negotiate. Browser ingress keeps its own allowlist and data/1 JSON protocol. No separate deployment or live Enterprise measurement was made. |
| wire, cbor, delta, GPUI hub and hubs | The hub already diffs view state and uses a connection-long downstream DEFLATE stream. A desktop request can additionally use the negotiated uplink. Each hub switch starts a fresh socket. |
| data, web/src/ws.ts, iOS and Android DataClient | Existing data/1 hello, shell.sync and thread.open cursors, JSON requests and negotiated deflate replies are unchanged. No phone or web client needs the desktop or inter-hub extensions. |

The protocol references for this revision are [Phone data](PHONE-DATA.md),
[Remote architecture](remote-architecture.md) and [Bots](bots.md). The named
INTERMACHINE_BOTS_SPEC.md is absent from this revision.

## Peer framing

The first hello goes in the legacy format before the handle becomes visible to
other senders. A connection never authorizes packed frames from a cached peer
version. A peer that omits the feature receives the original v2 or v1 framing.

A packed binary message starts with byte 9, an unsigned LEB128 sequence, a
kind and coding byte, and an unsigned LEB128 request ID for an RPC. Each
direction starts at sequence zero. The low nibble selects binary, request,
success reply, ordered live fragments, live end, feed rows or feed columns.
The high nibble selects literal, zlib, exact reference, common prefix and
suffix patch, sparse replacements, copying the previous run with edits on
an insertion, differenced JSON rows with zlib, or zero runs with zlib.
The coder compares actual packet sizes against v2. Plain v2 frames advance neither history. Adjacent queued
live frames can be grouped in runs of at most 32. A zero text length code
repeats the preceding text in the same group. Other lengths are biased by one.

Each history holds at most 64 bodies and 4 MiB. Index zero is the newest
body. Reconstruction precedes insertion. A bad reference, sequence gap or
invalid compressed packet closes the socket. Reconnect starts with empty
histories and the durable feed cursor. Feed items use the first 50 CBOR keys
and 61 words, frozen even if a future hub appends new entries. A lowercase
SHA-256 epoch travels as a marker byte 0xff and its 32 digest bytes.
Other epochs keep their literal UTF-8 spelling. A request retains the
absolute end cursor. Other frames encode the distance from the start.

Within a page, rows of the same width can use byte differences. A page with 64 or more
events can group values into columns by field tag. Each row retains its
sequence gap, field count and exact key order. Text, title and summary columns
carry digits in a separate stream so repeated phrases can compress across
different numbers. Other columns use independent predictors by value width.
An unrecognized key or non-object event selects
the row format. Predictors reset per page. A table can additionally use
run lengths for zero bytes before DEFLATE. The receiver bounds both
expansion steps. Values that exceed the codec limits or do not round-trip
fall back to v2.

On a signed direct HTTP request, `Accept-Encoding: bp-rows1, gzip` permits
the same independent row transform followed by zlib. A coded response
carries `Content-Encoding: bp-rows1`, a four-byte marker (`ff 42 50 31`),
the uncompressed transform length in unsigned LEB128, then the zlib
stream. The marker distinguishes the coded payload from gzip and JSON on
curl's stdout. A gzip-only offer never selects the row coding. A missing
offer returns the original body.

After a successful upload, at most four recent hashes are eligible for a
files.get offer. Only live cache entries can be offered, and the request pins
them until its reply. The owner checks permissions and reads the file as
usual before matching the full content hash. A reference must be for the full
file at offset zero. The client checks length and SHA-256 before returning the
original bytes. Cache misses and old clients get the existing payload.

A universal tenfold lossless guarantee for cold transfers is impossible.
There are 256^n possible n-byte inputs. For n greater than zero the number of
outputs of at most floor(n/10) bytes is the sum of 256^k from zero through
floor(n/10), strictly smaller than 256^n. A decoder with no prior content
cannot distinguish every input under that limit. An unchanged legacy
connection can also have a ratio of one. Measured misses still count in the
total.

## Verification log

Commands are relative to the worktree unless a crate or web directory is
specified. Rust builds used the local queue with `BP_NO_BOAT=1`, offscreen Qt
and no display. Exit codes in each row are in execution order. Interrupted
commands lost their exit status during a restart. Each was retried.
The log paths below are local scratch files. Run `scripts/wire-budget.py`
without arguments for a fresh result.

| Directory | Command | Exit codes | Notes |
| --- | --- | --- | --- |
| native/host | `../../scripts/cargo-q test --offline --bin backplane-hub wire_budget -- --nocapture` | 101, 0, 101, 0, 0 | Fixed fixture syntax before recording the baseline and HTTP helper visibility before the first comparison. |
| native/gpui | `../../scripts/cargo-q test --offline --bin backplane-gpui view_update_wire_budget -- --nocapture` | 0, 0, 0 | Baseline, first comparison and fresh budget run. |
| native/gpui | `../../scripts/cargo-q test --offline --bin backplane-gpui wire:: -- --nocapture` | 0 | Includes the final uplink frame measurements. |
| native/host | `../../scripts/cargo-q test --offline --bin backplane-hub wire_budget peerpack view_uplink_is_opt_in two_hubs_exchange_rpc_and_live_deltas -- --nocapture` | 1 | Cargo rejected multiple filters before the argument separator. |
| web | `bun test` | 0 | 391 passed. |
| web | `bunx --package typescript@7.0.2 tsc --noEmit -p .` | 0 | The project TypeScript version ran through Bun. |
| web | `bun build.ts --check` | 0 | Checked the tracked distribution. |
| root | `scripts/i18n-gate.sh` | 126 | Tracked without execute permission. |
| root | `bash scripts/i18n-gate.sh` | 0, 0, 0 | 6,384 keys. |
| root | `scripts/wire-budget.py .backplane/wire/trial2.log .backplane/wire/gpuitrial2.log` | 1 | First comparison missed the target. |
| native/host | `../../scripts/cargo-q test --offline` | 101, 0, interrupted, 101, 101 | The file recovery test needed a slice parameter. The next run passed with 5,809 tests and 61 ignored. A restart interrupted the subsequent build before it reported an exit status. The remote project test then observed new file bytes before the watcher published the reload status. The wait now includes both conditions within the original deadline. That test passed on rerun. A separate import timing test recorded 361 ms against its 300 ms limit. |
| native/gpui | `../../scripts/cargo-q test --offline` | 0, 0 | 1,509 passed, 9 ignored in the final run. |
| root | `scripts/windows-check.sh host` | 0 | Corrected host, all targets, x86_64-pc-windows-gnu. |
| root | `scripts/wire-budget.py .backplane/wire/focused.log .backplane/wire/gpuitrial2.log` | 1 | Intermediate aggregate 105,181 bytes. |
| root | `scripts/wire-budget.py .backplane/wire/final_bytes.log .backplane/wire/gpuitrial2.log` | 1 | Intermediate aggregate 103,514 bytes after adding zero runs and HTTP row coding. |
| native/host | `../../scripts/cargo-q test --offline --bin backplane-hub -- wire_budget peerpack view_uplink_is_opt_in two_hubs_exchange_rpc_and_live_deltas --nocapture` | 0, 0, 0, 0 | Corrected filter placement. The final run passed 15 tests. |
| root | `scripts/windows-check.sh all` | 1, 0, 0, interrupted, 0 | The first run compiled the host test before the slice fix. The final run passed both crates. |
| root | `scripts/wire-budget.py .backplane/wire/digest.log .backplane/wire/gpuitrial2.log` | 1 | The transfer and client samples missed 10×. |
| root | `scripts/wire-budget.py .backplane/wire/breakdown.log .backplane/wire/gpuitrial2.log` | 1 | 103,099 bytes across all eight samples. |
| native/host | `../../scripts/cargo-q test --offline -- --test-threads=6` | interrupted, 0 | All binaries combined had 5,811 passed, 61 ignored and no failures. Both timing checks passed. |
| root | `scripts/wire-budget.py` | interrupted, 1 | Fresh host and GPUI benchmark commands both exited 0. The independent integer check failed on transfer, client traffic and aggregate. |
| root | `git diff --check` and `git diff --cached --check` | 0 | No whitespace errors. |
