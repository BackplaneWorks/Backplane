# Catalog replay

Run `python3 bench/codemode/catalog.py BACKPLANE_DIR --parts PARTS_DIR` with tiktoken installed. Each directory holds one MCP definition per JSON file. Use the full frontier hardware catalog with KiCad and mechanical tools, outside a swarm. The script reads definitions only and prints aggregate counts. Keep the snapshots outside git.

The December 19 replay in `phase0.json` measures compact JSON under a tools key with o200k_base, as in Wing 2. The combined count includes the separate parts server in both runs. The full benchmark previously measured 40,873 tokens and projected 7,104 by omitting the parts server and invocation wrapper. The shipped projection includes tool_call and keeps independent servers available. With parts enabled, fetch the long KiCad reference from harness_guide and the two deferred tools viewer_render and thread_launch from tool_search. Without parts the core includes them directly.

The hub sends the short list to Pi, Oh My Pi, OpenCode, Grok and Muse. Claude, Codex and Antigravity retain native discovery. Changing the provider selection in discovery.rs restores the full list without changing dispatch. Use tool_search with an exact name and schema=true for a definition. tool_call resolves a single listed target before dispatch. Search adds no authority.

These are replayed schema tokens. Measure follow-up searches, success, retries, latency and cache-adjusted cost separately before expanding the pilot.

The [read-only pilot](pilot.md) is controlled separately. Its [first integrated run](phase1.json) records security outcomes and single-run controls on synthetic data. Re-run the suite after a gate or runtime change.
