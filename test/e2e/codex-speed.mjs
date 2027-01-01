// The speed chosen in a Codex conversation is the one its next turn runs at (#3930), over the REAL codex CLI and a real hub, against a model provider made up
// here on 127.0.0.1: no account, no model and no paid turn. The stand-in form in the hub's own tests is native/host/src/agents/tests/codex_speed.rs.
// Run it when the codex CLI the hub supports changes: how a resumed conversation takes a speed is the CLI's.
// usage: bun test/e2e/codex-speed.mjs HUB_BIN OUT_DIR [PORT]   (codex on PATH, or CODEX=<program>)  -> one line per change, a new OUT_DIR/codex-speed-* kept, exit 1 when one is wrong
// For all six changes between Normal, Fast and UltraFast: two turns at the first speed, two at the second. Judged by what the provider was sent
// (service_tier, and that the whole conversation is in the request) and by the usage the hub recorded for each turn.
import {spawn, execFileSync} from 'node:child_process';
import {createServer} from 'node:http';
import {mkdirSync, mkdtempSync, writeFileSync, readFileSync, openSync, symlinkSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {encode, decode} from '../wire.mjs';

const [BIN, OUT_ARG, PORT_ARG] = process.argv.slice(2);
if (!BIN || !OUT_ARG) { console.error('usage: bun codex-speed.mjs HUB_BIN OUT_DIR [PORT]'); process.exit(2) }
mkdirSync(OUT_ARG, {recursive: true});
const OUT = mkdtempSync(join(resolve(OUT_ARG), 'codex-speed-')), PORT = Number(PORT_ARG || 3937), MODEL = 'gpt-6.1-sol';
const CODEX = process.env.CODEX || execFileSync('sh', ['-c', 'command -v codex'], {encoding: 'utf8'}).trim();
const sleep = ms => new Promise(r => setTimeout(r, ms));
const HOME = join(OUT, 'home'), USER = join(OUT, 'user'), PROJ = join(OUT, 'proj'), PATHDIR = join(OUT, 'bin'), CX = join(USER, '.codex');
for (const d of [PROJ, CX, PATHDIR]) mkdirSync(d, {recursive: true});
symlinkSync(CODEX, join(PATHDIR, 'codex'));

// ---- the provider: says what it was sent, answers every request with a word and 100 tokens in, 5 out ----
const sent = [];
const provider = createServer((q, a) => {
  let body = ''; q.on('data', d => body += d); q.on('end', () => {
    if (q.method !== 'POST') { a.writeHead(404); a.end(); return }
    const b = JSON.parse(body); const words = JSON.stringify(b.input || []);
    sent.push({tier: b.service_tier ?? '', words});
    const ev = [{type: 'response.created', response: {id: 'r'}},
      {type: 'response.output_item.done', item: {type: 'message', role: 'assistant', id: 'm', content: [{type: 'output_text', text: 'heard'}]}},
      {type: 'response.completed', response: {id: 'r', usage: {input_tokens: 100, input_tokens_details: {cached_tokens: 40}, output_tokens: 5, output_tokens_details: {reasoning_tokens: 0}, total_tokens: 105}}}];
    a.writeHead(200, {'content-type': 'text/event-stream'}); a.end(ev.map(e => `event: ${e.type}\ndata: ${JSON.stringify(e)}\n\n`).join(''));
  });
});
await new Promise(r => provider.listen(0, '127.0.0.1', r));
const env = {PATH: `${PATHDIR}:${process.env.PATH}`, HOME: USER, LANG: 'C.UTF-8', BACKPLANE_NO_UPDATE: '1', TMPDIR: process.env.TMPDIR || '/tmp'};
// the CLI's own catalog, which is where both it and the hub read which speeds a model has
const catalog = execFileSync(CODEX, ['debug', 'models', '--bundled'], {env: {...env, CODEX_HOME: CX}, encoding: 'utf8', maxBuffer: 1 << 28});
const mine = JSON.parse(catalog).models.find(m => m.slug === MODEL); if (!mine) throw new Error(`this codex has no ${MODEL}`);
mine.additional_speed_tiers = ['fast', 'ultrafast'];
mine.service_tiers = [{id: 'priority', name: 'Fast', description: ''}, {id: 'ultrafast', name: 'Ultrafast', description: ''}];
writeFileSync(join(CX, 'catalog.json'), JSON.stringify({models: [mine]}));
writeFileSync(join(CX, 'models_cache.json'), JSON.stringify({fetched_at: new Date().toISOString(), models: [mine]}));
writeFileSync(join(CX, 'config.toml'), `model = "${MODEL}"\nmodel_provider = "here"\nmodel_catalog_json = ${JSON.stringify(join(CX, 'catalog.json'))}\n` +
  `[model_providers.here]\nname = "here"\nbase_url = "http://127.0.0.1:${provider.address().port}/v1"\nwire_api = "responses"\nrequires_openai_auth = false\nsupports_websockets = false\n`);
execFileSync('git', ['init', '-q', PROJ]);

const log = openSync(join(OUT, 'hub.log'), 'a');
const hub = spawn(BIN, ['--home', HOME, '--port', String(PORT), '--no-tailscale', '--foreground'], {env, stdio: ['ignore', log, log]});
const events = () => { try { return readFileSync(join(HOME, 'events.jsonl'), 'utf8').split('\n').flatMap(l => { try { return [JSON.parse(l)] } catch { return [] } }) } catch { return [] } };
const until = async (f, ms) => { for (const end = Date.now() + ms; ;) { const v = f(); if (v) return v; if (Date.now() > end) return null; await sleep(50) } };
let bad = 0;
try {
  for (let i = 0; ; i++) { try { if ((await fetch(`http://127.0.0.1:${PORT}/hello`)).status === 200) break } catch {} if (i > 300) throw new Error('hub did not answer /hello'); await sleep(100) }
  const ws = new WebSocket(`ws://127.0.0.1:${PORT}/ws?token=${readFileSync(join(HOME, 'token'), 'utf8').trim()}`); ws.binaryType = 'arraybuffer';
  const replies = new Map(); let id = 100;
  ws.onmessage = e => { try { const o = typeof e.data === 'string' ? JSON.parse(e.data) : decode(e.data); if (o.t === 'reply') replies.set(o.id, o) } catch {} };
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j });
  const rpc = async (m, p) => { const n = ++id; ws.send(encode({id: n, m, p})); const r = await until(() => replies.get(n), 30000); if (!r || r.ok === false) throw new Error(`${m}: ${r ? r.error : 'no reply'}`); return r };
  const speeds = await until(() => { try { return JSON.parse(readFileSync(join(HOME, 'models.cache'), 'utf8').split('\n')[0]).about.codex.speeds[MODEL] } catch { return null } }, 60000);
  if (!speeds || speeds.length !== 2) throw new Error(`the hub lists no speeds for ${MODEL}: ${JSON.stringify(speeds)}`);
  await rpc('project.add', {path: PROJ}); const project = (await until(() => events().find(e => e.$ === 'ProjectCreated'), 20000)).id;
  const MODES = [['', ''], ['fast', 'priority'], ['ultrafast', 'ultrafast']], NAME = {'': 'Normal', fast: 'Fast', ultrafast: 'UltraFast'};
  for (const a of MODES) for (const b of MODES) {
    if (a === b) continue;
    const t = (await rpc('thread.create', {project, title: 'speed', env: 'local', provider: 'codex'})).thread;
    await rpc('thread.modes', {thread: t, runtime: 'full-access', model: MODEL});
    const got = [], whole = [], used = [], key = `w${id}x`;
    for (const [n, [mode]] of [a, a, b, b].entries()) {
      await rpc('thread.speed', {thread: t, speed: mode});
      await rpc('turn.start', {thread: t, text: `${key}${n}`});
      const of = ty => events().filter(e => e.$ === ty && (e.thread === t || e.id === t));
      const over = await until(() => of('TurnChanged').filter(e => e.state !== 'running').length > n && of('TurnUsage').length > n, 60000);
      if (!over) throw new Error(`a turn did not end: ${JSON.stringify(of('ActivityLogged').slice(-3))}`);
      const r = sent.filter(s => s.words.includes(`${key}${n}`)).at(-1);
      got.push(r?.tier); whole.push([...Array(n + 1).keys()].every(k => r?.words.includes(`${key}${k}`)));
      const u = of('TurnUsage').at(-1); used.push((u.input || 0) + (u.cread || 0));
    }
    // one conversation at each speed: the change makes one, and no other turn does
    const made = events().filter(e => e.$ === 'SessionSet' && e.id === t && e.session).length;
    const ok = made === 2 && got.join() === [a[1], a[1], b[1], b[1]].join() && whole.every(Boolean) && used.every(u => u === 100); if (!ok) bad++;
    console.log(`${ok ? 'ok  ' : 'FAIL'} ${NAME[a[0]]} to ${NAME[b[0]]}: service_tier ${got.map(x => x || 'none').join(', ')}; whole conversation sent ${whole.every(Boolean)}; conversations ${made}; input tokens counted ${used.join(', ')}`);
  }
} catch (e) { bad++; console.error(String(e?.stack || e)) } finally {
  const gone = new Promise(r => hub.once('exit', r)); hub.kill('SIGTERM'); await Promise.race([gone, sleep(15000)]); try { hub.kill('SIGKILL') } catch {}
  provider.close();
}
process.exit(bad ? 1 : 0);
