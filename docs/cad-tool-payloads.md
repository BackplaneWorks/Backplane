# What the CAD tools send an agent

Measured against SolidCraft 0.79 over its MCP stdio server (`mcp --headless --compact`, all tools on) with a plain
60 x 40 x 12 mm box. Bytes are the text or base64 in the reply. JSON replies are already compact, no tool returns STEP
text, and exports return a path.

## Pictures

Four views (iso, front, top, right) at 560 x 420, as `solidcraft_look` asks for them:

| Engine | Ground grid on | Grid off |
|---|---|---|
| 0.79 | 785,124 | 54,436 |
| 0.67 | 483,944 | 52,180 |

The grid is many one-pixel lines over a gradient, which PNG barely compresses: the iso view alone is 553 KB with it.
`solidcraft_look` leaves it out; the origin's axes stay. `solidcraft_screenshot` still draws it for a model render unless
told `grid: false`.

## Text

| Call | Bytes | Leaner |
|---|---|---|
| `skill_reference` solidcraft-modeling | 39,102 | read once per session |
| `list_commands` | 36,854 | `find_commands` with `fields:["id","input"]`: 1,793 |
| `describe_command` with `schemas:true` | 15,615 | without `schemas`: 2,825 |
| `find_commands` "fillet" | 5,898 | with `fields`: 1,793 |
| `body_topology` of a box | 2,507 | filter by face kind |
| `inspect_design` | 684 | `timeline:"summary"`, `bodies:"names"`: 291 |
| `measure` | 563 | `summary:true`: 224 |

The last three grow with the design; the others do not.

## Tool list

Upstream's list is 99,913 bytes for 42 tools. Backplane hides 11, drops output schemas and caps descriptions at 1,400
bytes, which leaves about 84.7 KB. Shorter wording for the `design` and `document` arguments, repeated on most tools,
takes it to about 83.1 KB. The rest is upstream's argument schemas (`export` alone is 8.6 KB), kept whole because an agent
needs them to call the tool. A project with nothing mechanical lists only `solidcraft_call` and `solidcraft_status`.
