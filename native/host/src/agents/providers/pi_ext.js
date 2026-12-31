// Written by Backplane for its Pi threads; rewritten before every turn.
// The thread's Backplane MCP server, the built-in parts search (pcbparts,
// BACKPLANE_PI_PCBPARTS, unset when it is off), and an approval before each
// tool the thread's mode does not allow (BACKPLANE_PI_MODE: ask, edit or allow).
export default function (pi) {
  const url = process.env.BACKPLANE_PI_MCP || '';
  const parts = process.env.BACKPLANE_PI_PCBPARTS || '';
  const mode = process.env.BACKPLANE_PI_MODE || 'ask';
  if (url) pi.registerMcpServer('backplane', { url, exposure: 'direct', description: 'Backplane: this thread, its project, viewers and other threads' });
  if (parts) pi.registerMcpServer('pcbparts', { url: parts, exposure: 'direct', description: "Parts search: the fab's stock, Mouser, DigiKey" });
  const servers = JSON.parse(process.env.BACKPLANE_PI_SERVERS || '[]');
  delete process.env.BACKPLANE_PI_SERVERS;
  for (const server of servers) {
    const entries = values => Object.fromEntries(values.map(({ name, value }) => [name, value]));
    if (server.type === 'sse') continue; // Pi supports streamable HTTP and stdio.
    // Pi's file format treats !command and ${VAR} as expressions. ACP headers are literals.
    if ((server.headers || []).some(({ value }) => value.startsWith('!') || value.includes('${'))) continue;
    const transport = server.command
      ? { command: server.command, args: server.args, env: entries(server.env || []) }
      : { url: server.url, headers: entries(server.headers || []) };
    pi.registerMcpServer(server.name, { ...transport, exposure: 'direct' });
  }
  // Pi lists MCP tools in the order the servers answered, which differs from start to start (a process per turn). One order in
  // every request instead, so that its front, and with it the model's prompt cache, stays the same.
  const rank = tool => { const name = String(tool?.name || tool?.function?.name || '');
    return name.startsWith('mcp__backplane__') ? 1 : name.startsWith('mcp__pcbparts__') ? 2 : /^mcp__|_mcp_resource/.test(name) ? 3 : 0; };
  const inOrder = tools => {
    const mark = tools.at(-1)?.cache_control; // the cache's mark belongs to the place, not to the tool
    const out = tools.map((tool, i) => [rank(tool), i, tool]).sort((a, b) => a[0] - b[0] || a[1] - b[1]).map(x => x[2]);
    if (!mark || out.at(-1) === tools.at(-1)) return out;
    return out.map((tool, i) => {
      if (i === out.length - 1) return { ...tool, cache_control: mark };
      if (tool !== tools.at(-1)) return tool;
      const { cache_control, ...rest } = tool; return rest;
    });
  };
  pi.on('before_provider_request', ({ payload }) => {
    if (!Array.isArray(payload?.tools)) return;
    return { ...payload, tools: inOrder(payload.tools.map(t => Array.isArray(t?.functionDeclarations) ? { ...t, functionDeclarations: inOrder(t.functionDeclarations) } : t)) };
  });
  const reads = new Set(['read', 'grep', 'find', 'ls']);
  const edits = new Set(['edit', 'write']);
  // Pi's own tools the company's policy takes away (BACKPLANE_PI_DENIED), in every mode.
  const denied = new Set((process.env.BACKPLANE_PI_DENIED || '').split(',').filter(Boolean));
  pi.on('tool_call', async (event, ctx) => {
    const name = String(event.toolName);
    if (denied.has(name)) return { block: true, reason: 'Blocked by your organization\'s policy.' };
    if (mode === 'allow' || reads.has(name) || name.startsWith('mcp__backplane__') || name.startsWith('mcp__pcbparts__')) return;
    if (mode === 'edit' && edits.has(name)) return;
    const ok = await ctx.ui.confirm('backplane:approval', JSON.stringify({ tool: name, input: event.input }), { signal: ctx.signal });
    if (!ok) return { block: true, reason: 'The user declined this tool call.' };
  });
}
