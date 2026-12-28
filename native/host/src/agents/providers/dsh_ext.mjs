// Backplane's plugin for DeepSeek Harness (`dsh --patch <home>/deepseek/backplane.yml`; agents/providers/deepseek.rs writes both files).
// It does what dsh's ACP server has no call for:
//  - a resumed session takes the thread's permission mode as it is now. dsh keeps the one the session was made with, so a thread turned from
//    full access to supervised would still write anywhere. A throw here stops the session from opening: it never runs with the wrong mode;
//  - in every mode but full access, a tool of the person's own MCP servers is asked for first: dsh runs those with no approval of its own.
//    Backplane's tools and its parts search are not asked for, as in Pi's threads (pi_ext.js);
//  - a refused key is said without the server's words, which can repeat the key: only dsh knows, by its code, that it was a refusal.
//    Every model call goes through `llm/stream`: a turn's, a subagent's, a summary's;
//  - a turn dsh ends because its account was signed out is told to Backplane: over ACP it looks like one that finished;
//  - `config.list`: print the models as one JSON line and exit. Opening an ACP session to read them would leave a session on disk each time.
export const name = 'backplane'
export const inject = ['llm', 'permissionPresets']

const FULL = 'danger-full-access'
// backplane.yml has the ACP server wait for this: dsh goes on without a plugin that did not load, and would then take a turn unguarded
const READY = 'backplaneReady'
// A tool of ours by its whole name: `__` in the rest, or `_` before it, is another server whose name begins like ours (`backplane__x`)
const ours = name => /^mcp__(backplane|pcbparts)__(?!_)(?!.*__)/.test(name)

export function apply(ctx, config) {
  if (config?.list) { setTimeout(() => { void list(ctx) }, 0); return }
  const want = process.env.DSH_PERMISSION_MODE
  if (!want) return
  // backplane.yml sets what each mode means over the person's own dsh config; a mode that means anything else runs nothing
  const preset = ctx.permissionPresets.resolve(want)
  if (preset.sandbox !== want || preset.approval !== (want === FULL ? 'never' : 'ask')) throw new Error(`backplane: dsh's permission mode ${want} has been redefined`)
  ctx.on('agent/created', ({ agent }) => {
    const { session } = agent
    // a subagent keeps the narrower mode dsh pins it to; it is only ever narrowed here
    if (session.header.origin === 'subagent' && want !== 'read-only'
      && (want === FULL || ctx.permissionPresets.current(session) !== FULL)) return
    ctx.permissionPresets.set(session, want)
  })
  ctx.on('llm/stream', (_options, next) => withoutKeys(next()), { global: true, prepend: true })
  ctx.on('session/event', (session, { type, data }) => {
    if (type !== 'turn/end' || session.header.origin === 'subagent' || data.reason.reason?.reason !== 'deepseek-account/signed-out') return
    process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'backplane/signed_out' })}\n`)
  })
  ctx.provide(READY, true)
  if (want === FULL) return
  ctx.on('tools/pre-execute', async (exec, next) => {
    const name = String(exec.name)
    const found = await next()
    if (found.kind !== 'allow' || !name.startsWith('mcp__') || ours(name)) return found
    return { kind: 'ask', reason: `${name} is a tool of an MCP server` }
  }, { prepend: true })
}

async function* withoutKeys(chunks) {
  for await (const chunk of chunks) {
    const failure = chunk.type === 'finish' ? chunk.reason.failure : undefined
    const refused = failure && (['AUTH', 'INVALID_CREDENTIAL'].includes(failure.code) || [401, 403].includes(failure.status))
    yield refused ? { ...chunk, reason: { ...chunk.reason, failure: { ...failure, message: 'invalid_credential' } } } : chunk
  }
}

async function list(ctx) {
  const models = []
  for (const p of ctx.llm.listProviders()) {
    let found = []
    try { found = await ctx.llm.listModels(p.id) } catch { /* a provider that cannot list offers none */ }
    for (const m of found) {
      let info
      try { info = await ctx.llm.resolveModelInfo(p.id, m.id) } catch { /* listed without its efforts */ }
      models.push({ id: `${p.id}/${m.id}`, name: m.name, provider: p.name, efforts: (info?.reasoning?.efforts ?? []).map(e => String(e.id)) })
    }
  }
  process.stdout.write(`${JSON.stringify({ backplane: 'models', models })}\n`, () => process.exit(0))
}
