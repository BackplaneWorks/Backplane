# KiCad Code Mode benchmark

**The beta cut eight MCP calls to four and estimated input by 64%.** Saved designs agreed across both arms in four paired runs. The additional checks cost 1.09 seconds of median tool time. Use this mode for filtered queries and related edits, especially when a model would otherwise have to read large tables. A simple single edit still fits the direct tool well.

## Results

Medians over four independent pairs with alternating order, rounded for display. [Per-run measurements](results.json) include each task, source hashes and assertions. [Reproduction and design](README.md) cover the setup.

| Metric | Direct KiCad tools | KiCad Code Mode |
|---|---:|---:|
| Initial full MCP catalog, tokens | 26,723 | 22,869 |
| KiCad portion, tokens | 8,082 | 4,228 |
| MCP round trips | 8 | 4 |
| New tool reply tokens | 20,850 | 2,719 |
| Total input including history | 348,745 | 125,816 |
| Cached input with no reuse | 0 | 0 |
| Potential cached input with perfect prefix reuse | 300,295 | 99,566 |
| Output for tool arguments and names | 877 | 662 |
| Estimated USD with no reuse | 0.885 | 0.324 |
| Estimated USD with perfect reuse | 0.209 | 0.100 |
| Measured tool wall time | 3.026 s | 4.120 s |
| Range | 2.821–3.383 s | 3.928–4.465 s |

| Workflow | Direct calls | Code calls | Direct ms | Code ms | Direct reply tokens | Code reply tokens |
|---|---:|---:|---:|---:|---:|---:|
| StickHub resistor query, value edit and ERC | 2 | 1 | 953 | 1,192 | 3,244 | 1,720 |
| StickHub placement, routing, zone, values and DRC | 2 | 1 | 1,584 | 2,418 | 10,795 | 945 |
| StickHub BOM and library comparison | 2 | 1 | 211 | 209 | 3,010 | 28 |
| ECC83 v2 cross-document inventory | 2 | 1 | 282 | 305 | 3,802 | 27 |

The direct arm uses bulk selectors and multiple finds in a single call where possible. Both arms use the same build, including the additive footprint library ID when requesting fields. Code Mode replaces the long startup description of `kicad_edit` with a pointer to the existing on-demand reference. The catalog reduction includes that change. Both arms retain the direct tools. The exact catalog depends on the provider, context tier, project and other enabled tools.

## Quality and failure behavior

| Check on fresh copies | Direct | Code Mode |
|---|---|---|
| Saved requested changes | 32/32 | 32/32 with automatic readback |
| KiCad ERC, DRC, schematic parity, unconnected items | All zero | All zero |
| Netlist compared to original | 47 nets, 266 pin memberships unchanged | Same |
| Geometry and properties against independent expected changes | Matched | Matched |
| 13 resistor MPNs, values, unit costs and actual footprint library IDs | No mismatches or orphans | Same |
| ECC83 v2 inventory | 25 symbols, 15 footprints, 13 nets | Same |
| Invalid input and recovery | Unmatched selector rejected, corrected call succeeded | Invalid script, wildcard, raw edit, wrong document, footprint custom fields, partial snapshot, external path and person override rejected, corrected call succeeded |
| Save and reversibility | Native inverse batches restored normalized originals | Same, using direct native inverse batches |
| Deferred notices | None observed | None observed |

The PCB workload moves four unconnected logos by 0.05 mm, narrows a specific +5V segment from 0.60 to 0.55 mm, names the front GND zone and synchronizes 13 resistor values with the schematic. Both sides append the ohm symbol to existing values. There is no part substitution. The script compares the exported XML pin membership, item counts, segment coordinates, widths, layers and nets, via geometry, zones, placements, properties, rules and schematic geometry. It compares full filled polygon vertices between arms and rejects duplicate property names. The expected design uses the repository's read-only normalizer at full coordinate precision, with numeric net IDs mapped to names. KiCad may change serialization, ordering and generated identities. The checks cover these design semantics. They do not establish byte equality or fidelity for every KiCad object type.

During development, a separate disposable-copy probe exposed duplicate custom footprint properties on a native field update with this KiCad build. A map keyed by field name hid the duplicate. New custom fields on logos also produced footprint-library warnings. The beta refuses all custom footprint-field writes. The underlying direct tool still has this limitation. Values and placement use the native operations tested here.

The scripted probes also check default preview, unavailable guest APIs and unchanged board and schematic hashes after refused edits. Real concurrent person edits and deferred merges were outside this test. There is no atomic undo spanning the two documents.

## Separate embedded undo test

The headless server returned no co-edit change history. A follow-up check opened a fresh StickHub copy in the GPUI board editor on a private Xvfb display with the same KiCad build. For each interface the probe renamed the front ground zone, confirmed the saved name and zero DRC findings, and selected the new agent sequences for that zone from `GetChanges`. Both interfaces produced two entries, the edit and an automatic zone refill. Calling `UndoAgentChange` for the refill and then the edit succeeded in both arms. After `SaveDocument`, the original live zone row and normalized board matched. No notices arrived. Independent DRC and parity checks were clean. This exercised the native selective undo API used by the Agents pane. The timings above exclude this check.

## Measurement boundaries

The [fixture](fixture.mjs) starts a temporary Backplane hub and a holding stand-in. [The driver](compare.py) calls the actual MCP server and KiCad 10.99.0-bp.17.4 over the normal IPC path. Both arms warm the StickHub documents before timing. Each timing sums elapsed MCP request/response intervals including native save and checks. It excludes fixture setup, validation probes, independent verification, inverse batches, local token counting and model latency. Four fewer model round trips would offset the observed overhead at roughly 274 ms per avoided round trip. No model latency or model success rate was measured.

There were no provider calls, billed tokens or observed cache hits. Token counts are transcript estimates from tiktoken 0.14.0 with `o200k_base` on compact JSON for the real tool catalog, calls and results. One request initially sees the tool catalog. Each subsequent request sees the catalog and all previous call/result pairs, including one request after the last result. Output counts only the tool calls. Text prompts, reasoning, final prose, protocol-specific wrappers and optional help calls are excluded. Random scratch paths cause small changes. The two cache scenarios count either zero hits or perfect reuse of the preceding input prefix. Potential cached tokens are a subset of total input. Costs use the repository's GPT-5.4 example rates of USD 2.50, 0.25 and 15.00 per million fresh input, cached input and output tokens respectively. These are sensitivity estimates for a fixed workflow.
