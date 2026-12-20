# KiCad Code Mode beta

On a Linux x86-64 or ARM64 hub, turn on **Settings → Labs → KiCad Code Mode** and start a new thread. The setting belongs to the hub and defaults to off. Desktop, Web, iOS and Android control the same key, `labs.kicad_code`. Turning it off removes the tool and stops new dispatches, including calls made with a previously advertised schema. A native commit already in progress finishes.

## What carries over from SolidCraft

[SolidCraft #35060](https://github.com/tangency-labs/solidcraft/pull/35060) makes editable History a static TSX representation tied to a design. Its bounded reader, schema-derived command vocabulary, diagnostics, explicit file grants and revision check let a person round-trip a supported history. That source is data. Running trusted executable scripts is a separate feature.

KiCad owns an object graph that other editor clients can change. A lossless editable project source would require a second implementation of KiCad's file formats, identities, library resolution and undo. This beta instead adopts the narrow vocabulary, introspection, diagnostics and stale-input check. It runs a short query or transformation against live item rows. Only KiCad owns persistence. There is no source attachment or TSX round trip.

Backplane's [read-only pilot](../pilot.md) at `acadc1431a` supplies the authorization code and sealed QuickJS worker. Its four read tools and its opt-in stay independent. The KiCad worker receives JSON rows and has no callTool bridge. The host refuses tool frames in that mode, even from a compromised guest. Linux seccomp, the existing memory and CPU limits, the five-second wall limit and process cleanup still apply. The 32 KiB limits cover the script and its JSON return value. Host-side queries and save checks take additional time.

## Tool contract

Call `kicad_code` with `{"describe":true}` for the [declarations](../../../native/host/src/agents/mcp/kicad_code.d.ts), supported filters, limits and an example. These are documentation for a JavaScript function body. The Rust host validates every request and returned edit. The worker cannot read the project directory, invoke shell commands or supply raw IPC.

For example, to count resistors with missing part numbers and preview a review field on those symbols, pass the following arguments after following the pinned KiStack guidance.

```json
{
  "path": "/workspace/boards/controller/controller.kicad_sch",
  "read": {"symbol": {"ref": "R*"}},
  "code": "const missing = rows.symbol.filter(s => !s.fields.MPN); return {value: missing.map(s => s.ref), edits: missing.map(s => ({id:s.id, fields:{Review:'Missing MPN'}}))}"
}
```

- Use an existing canonical board or root schematic inside the thread's project with a matching project file. The host checks linked files and schematic hierarchy paths. Use narrow filters. Incomplete reads fail before evaluation.
- Request up to eight kinds, one filter per kind. The opposite document comes from the same stem. Join symbols and footprints by reference and compare the schematic Footprint field to the board's library ID. Repeated units or references need explicit handling. Query pads, tracks, vias, arcs, nets, zones, wires, junctions, labels and no-connects for context.
- Use `apply:true` only when the intended change is clear. Each invocation computes a fresh plan. Preview does not reserve a revision for a later call. The host accepts at most 64 distinct exact IDs from the named document. It allows symbol values and custom fields, footprint values and placement, track width and a subset of zone properties. Use the standard tools for creation, deletion, connectivity changes, unsupported properties and standalone checks.
- A script error returns a bounded diagnostic. Invalid edits identify the zero-based edit index. The host checks access to the outer tool and to the native operation at dispatch time. Enterprise policy requires both MCP use and board writes even for a preview. Approval restrictions, unknown tools, masked arguments and stale processes fail closed.
- A write takes the document writer lock, re-reads all requested rows, checks the person selection, recent activity and unsaved state, and refuses an open raw commit. Ask the person before touching their work. The script cannot set an override. This is optimistic validation of the requested rows. The live KiCad editor still arbitrates changes arriving during IPC.
- The host groups identical assignments to distinct IDs into one native selector and submits one `kicad_edit` batch for one document. The normal engine controls its commit, actor undo, save, checks and any partial-failure diagnostics. Cross-document operations require separate calls. Between changes to a schematic and its board, parity can temporarily differ. Inspect `edit.check` even after a confirmed save.
- Success requires the saved path and a fresh IPC readback of every requested property. Missing confirmation is an error, including when the native edit may already have landed. Inspect before retrying. For deferred updates the host requests `kiapi.backplane.coedit.GetNotices` and surfaces the native result. `ISC_DEFERRED` may merge later. The beta cannot delete items. For `IDS_DEFERRED` from direct tools, check notices and re-read as well.

## Reproduction

Run on an isolated Linux test machine with Bun, a compiled hub, the matching installed KiCad runtime including demos, and Python with tiktoken 0.14.0. Build through the remote build queue. Choose a free test port and set `KICAD_RUNTIME` to the absolute runtime directory containing `bin/kicad-cli`.

```bash
. scripts/lib-bptmp.sh
(cd native/host && BUILD_SLOTS=0 BQ_OFFLOAD_AFTER=0 BP_BOAT_POOL=8 ../../scripts/cargo-q build --profile fast --bin backplane-hub)
out=$(mktemp -d "$BP_TMP/kicad-results.XXXXXXXX")
uv venv "$out/env"
uv pip install --python "$out/env/bin/python" tiktoken==0.14.0
export PYTHON="$out/env/bin/python" TIKTOKEN_CACHE_DIR="$out/enc"
for i in 1 2 3 4; do
    if [ $((i % 2)) = 1 ]; then
        bench/codemode/kicad/run.sh "$KICAD_RUNTIME" 18986 --candidate-first > "$out/$i.json" || break
    else
        bench/codemode/kicad/run.sh "$KICAD_RUNTIME" 18986 > "$out/$i.json" || break
    fi
done
```

Each run creates a private temporary hub with a holding stand-in, no display, and separate copies for both arms. It prints only the metrics JSON on stdout. The temporary hub's signed MCP URL and logs stay in its private scratch directory. Do not publish them. The harness measures real MCP calls, including saves and checks. No model account is required. See [results and limitations](report.md).
