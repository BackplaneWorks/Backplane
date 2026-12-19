# Read-only Code Mode pilot

Use a Linux x86-64 or arm64 hub. Enable **Settings → MCP → Built in → Code Mode (read-only pilot)**. Start a fresh thread in a project and ask the agent to use `code_run` to count the files and folders at the project root. For example, the tool accepts this async function body in its `code` field.

```js
const {entries} = await callTool("files_list", {path: ""})
return {
  files: entries.filter(e => e.kind === "file").length,
  folders: entries.filter(e => e.kind === "folder").length
}
```

The result has a `value` and a host-observed `calls` count. The setting is per hub and off by default. Turning it off interrupts running evaluations. If the sandbox is unavailable, use ordinary tool calls. macOS, Windows and unsupported architectures report the sandbox as unavailable. A phone connected to a Linux hub uses that hub's sandbox.

## Boundaries

The implementation separates presentation (`agents/discovery.rs`), permission checks (`agents/mcp/gate.rs`), evaluation (`agents/mcp/pilot.rs`) and the worker (`native/host/cm-jail`). The provider's own composition feature, including Codex, uses the same authenticated MCP endpoint as ordinary calls. The hub sees individual requests there. Only Backplane's worker has a host-owned evaluation, nested origin and budget. No client argument can switch origin or assert approval.

1. Count every worker call attempt. Terminate on attempt 65.
2. Require the current agent generation and running turn. Cancel on replacement, end of turn, revocation, opt-out, disconnection or timeout.
3. Check exact membership in the thread's full catalog. A hidden tool and an unknown name produce the same error.
4. Only four local reads can be nested. Reject other names, recursion and unrecognized arguments. Apply thread mode, standing rules and mail restrictions.
5. There is no nested forwarding path, parts search or external MCP, even for a server enabled for ordinary use.
6. Check the current Enterprise session and capability for each call. The pilot also requires permission to use MCP.
7. Reject arguments changed by the vault mask. Mask replies before the guest sees them and again on output. Refuse partial file reads and oversized results. The mask covers known values, not arbitrary confidential project data.
8. Only the outer response can take waiting steering messages. Script output is always data inside the result.

| Call | Arguments | Result |
| --- | --- | --- |
| `files_list` | optional project-relative `path` | `entries` |
| `files_read` | project-relative `path` without hidden components | complete text up to 64 KiB |
| `thread_list` | empty object | `threads` in the caller's normal scope |
| `thread_read` | local `threadId`, optional `limit` of 1–40 | `status` and recent `entries` |

The Linux build embeds a separate QuickJS-NG executable. The hub starts a fresh sealed image with empty environment and two pipes. Before accepting code, the worker restricts file descriptors, installs Landlock and seccomp, and probes the restrictions. A failed startup never runs the script. The worker has no system or network bindings. The host accepts only bounded, sequenced frames. Limits are two simultaneous evaluations per hub, five seconds elapsed, three CPU seconds, 64 MiB JS heap, 128 MiB address space, 32 KiB each for code and result, 512 KiB per frame and 2 MiB of cumulative frame payloads.

## Re-evaluation

Run the Linux regression on a sandbox-capable fleet builder, from `native/host`.

```sh
../../scripts/cargo-q test --locked --offline --bin backplane-hub agents::tests::code_mode::wing1 -- --nocapture
```

The fixture uses a temporary hub, stand-ins, synthetic project files and isolated synthetic vault values. It exercises the real HTTP endpoint and worker. Check the board audit and three thread reads first. Failed startup or a broken positive control fails the suite. The adversarial cases follow Wing 1 with harmless payloads, the production tool names and an advertised external test double. The reverse, hex and split-read cases use a readable fixture so file-name filtering alone cannot pass them.

Keep aggregate call counts, framed bytes, elapsed time and outcomes. The pilot logs these figures and per-call decisions without source, paths, arguments or results. For a later evaluation, compare identical tasks using direct parallel calls, native composition and the worker. Record accuracy, retries, searches, input and generated tokens, cache hits and latency separately. Do not use this synthetic suite to infer model quality or justify enabling the pilot by default.
