// Backplane's plugin for DeepSeek Harness (`dsh --patch <home>/deepseek/backplane.yml`; agents/providers/deepseek.rs writes both files).
// It does what dsh's ACP server has no call for:
//  - a resumed session takes the thread's permission mode as it is now. dsh keeps the one the session was made with, so a thread turned from
//    full access to supervised would still write anywhere. A throw here stops the session from opening: it never runs with the wrong mode;
//  - `config.list`: print the models as one JSON line and exit. Opening an ACP session to read them would leave a session on disk each time.
export const name = 'backplane'
export const inject = ['llm', 'permissionPresets']

const FULL = 'danger-full-access'

export function apply(ctx, config) {
  if (config?.list) { setTimeout(() => { void list(ctx) }, 0); return }
  const want = process.env.DSH_PERMISSION_MODE
  if (!want) return
  ctx.on('agent/created', ({ agent }) => {
    const { session } = agent
    // a subagent keeps the narrower mode dsh pins it to; it is only ever narrowed here
    if (session.header.origin === 'subagent' && want !== 'read-only'
      && (want === FULL || ctx.permissionPresets.current(session) !== FULL)) return
    ctx.permissionPresets.set(session, want)
  })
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
