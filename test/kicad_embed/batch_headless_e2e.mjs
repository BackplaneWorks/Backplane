// Linux, local test hub only. Source scripts/lib-bptmp.sh, then run:
// node test/kicad_embed/batch_headless_e2e.mjs HUB_BINARY KICAD_CLI [PORT]
import assert from 'node:assert/strict';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {startHub, stopHub, client, makeStandins, sleep} from '../perf/lib.mjs';

const [bin, cli, port = '3989'] = process.argv.slice(2);
assert(bin && cli && process.env.BP_TMP && Number(port) >= 3799);
const work = mkdtempSync(resolve(process.env.BP_TMP, 'batch-'));
const project = work + '/project';
const standins = work + '/bin';
const out = work + '/result';
for (const dir of ['project', 'user/.cache', 'user/.config/kicad', 'user/.local/share', 'user/.local/state'])
    mkdirSync(work + '/' + dir, {recursive: true});
makeStandins(standins);
writeFileSync(standins + '/claude', String.raw`#!/usr/bin/env python3
import json, os, sys, traceback, urllib.request
from pathlib import Path

if "--mcp-config" not in sys.argv:
    sys.exit(0)

def say(obj):
    print(json.dumps(obj), flush=True)

say({'type': 'system', 'subtype': 'init', 'session_id': 'batch-standin'})
sys.stdin.readline()
out = Path(os.environ['BATCH_OUT'])
try:
    cfg = sys.argv[sys.argv.index('--mcp-config') + 1]
    url = json.loads(cfg if cfg.lstrip().startswith('{') else Path(cfg).read_text())['mcpServers']['backplane']['url']
    seq = 0

    def edit_raw(ext, ops, create=False, stem='demo'):
        nonlocal seq
        seq += 1
        path = str(out.parent / 'project' / 'boards' / stem / (stem + '.kicad_' + ext))
        args = {'path': path, 'ops': ops, 'create': create, 'show': False, 'check': False}
        req = {'jsonrpc': '2.0', 'id': seq, 'method': 'tools/call', 'params': {'name': 'kicad_edit', 'arguments': args}}
        request = urllib.request.Request(url, json.dumps(req).encode(), {'content-type': 'application/json', 'accept': 'application/json'})
        res = json.load(urllib.request.urlopen(request, timeout=180))['result']
        return bool(res.get('isError')), json.loads(res['content'][0]['text']), Path(path)

    # 1. P1-6 pre-commit validation runs BEFORE `create` writes files to disk.
    is_err, body, bad_path = edit_raw('pcb', [{'set': 'R1', 'exclude_from_bom': True}], create=True, stem='never_created')
    assert is_err and 'exclude_from_bom' in body.get('error', ''), body
    assert not bad_path.exists(), f'pre-commit validation should prevent creating {bad_path}'

    # 2. Create schematic + board, add R1 on schematic.
    is_err, body, sch_path = edit_raw('sch', [{'add': [{'symbol': {'lib': 'Device:R', 'ref': 'R1', 'value': '10k', 'footprint': 'Resistor_SMD:R_0603_1608Metric', 'at': [50.8, 50.8]}}]}], create=True)
    assert not is_err, body
    is_err, body, pcb_path = edit_raw('pcb', [], create=True)
    assert not is_err, body

    # 3. P1-6 delete {optional: true} returns {deleted: 0} on 0-match without aborting batch.
    is_err, body, _ = edit_raw('sch', [
        {'delete': {'kind': 'junction', 'near': [0, 0, 5000], 'optional': True}},
        {'delete': {'kind': 'symbol', 'ref': 'R999'}, 'optional': True},
        {'set': 'R1', 'value': '4.7k'},
    ])
    assert not is_err, body
    assert body['results'][0] == {'deleted': 0}, body
    assert body['results'][1] == {'deleted': 0}, body
    assert body['results'][2]['updated'][0]['value'] == '4.7k', body

    # 4. P1-6 resumable split report (`committed_through` + `dropped_ops` on MCP error JSON).
    is_err, body, _ = edit_raw('sch', [
        {'add': [{'symbol': {'lib': 'Device:R', 'ref': 'R2', 'value': '1k', 'at': [76.2, 50.8]}}]},
        {'find': {'kind': 'symbol', 'ref': 'R2'}},
        {'set': 'NONEXISTENT_REF', 'value': '2k'},
        {'set': 'R1', 'value': '2.2k'},
    ])
    assert is_err, body
    assert body.get('committed_through') == 1, body
    assert body.get('failed_op') == 3, body
    assert body.get('committed_saved') is True, body
    assert isinstance(body.get('dropped_ops'), list) and len(body['dropped_ops']) == 3, body
    # Fix failing op in dropped_ops and replay remainder without duplicating R2!
    replay = body['dropped_ops']
    replay[1] = {'set': 'R2', 'value': '2k'}
    is_err, body2, _ = edit_raw('sch', replay)
    assert not is_err, body2
    is_err, found, _ = edit_raw('sch', [{'find': {'kind': 'symbol', 'ref': 'R2'}}])
    assert not is_err and len(found['results'][0]['rows']) == 1 and found['results'][0]['rows'][0]['value'] == '2k', found

    # 5. P3-1: `import_netlist` + `place_footprint` (with `ref` + `value`) in ONE kicad_edit call!
    is_err, body, _ = edit_raw('pcb', [
        {'import_netlist': True},
        {'place_footprint': {'lib': 'Resistor_SMD:R_0603_1608Metric', 'at': [30.0, 30.0], 'ref': 'R99', 'value': '100k'}},
    ])
    assert not is_err, body
    assert body['results'][1]['placed'][0]['ref'] == 'R99', body
    assert body['results'][1]['placed'][0]['value'] == '100k', body
    is_err, check_fp, _ = edit_raw('pcb', [{'find': {'kind': 'footprint', 'ref': 'R99'}}])
    assert not is_err and len(check_fp['results'][0]['rows']) == 1 and check_fp['results'][0]['rows'][0]['value'] == '100k', check_fp

    result = 'ok'
except Exception:
    result = traceback.format_exc()

out.with_suffix('.tmp').write_text(result)
out.with_suffix('.tmp').rename(out)
say({'type': 'result', 'subtype': 'success', 'is_error': False, 'result': 'done', 'session_id': 'batch-standin'})
for _ in sys.stdin:
    pass
`);

const user = work + '/user';
const h = await startHub({
    bin: resolve(bin),
    home: work + '/home',
    port: Number(port),
    standins,
    log: work + '/hub.log',
    extraEnv: {
        HOME: user,
        XDG_CONFIG_HOME: user + '/.config',
        XDG_CACHE_HOME: user + '/.cache',
        XDG_DATA_HOME: user + '/.local/share',
        XDG_STATE_HOME: user + '/.local/state',
        KICAD_CONFIG_HOME: user + '/.config/kicad',
        BACKPLANE_KICAD_CLI: resolve(cli),
        BACKPLANE_KIPC_BIN: '',
        BATCH_OUT: out,
    },
});
try {
    const c = await client(h, {});
    c.send('project.add', {path: project});
    const p = await c.until(10000, () => c.seen.find(x => x.$ === 'ProjectCreated'));
    c.send('thread.create', {project: p.id, title: 'batch', env: 'local'});
    const t = await c.until(10000, () => c.seen.find(x => x.$ === 'ThreadCreated' && x.title === 'batch'));
    await c.until(10000, () => c.seen.find(x => x.$ === 'ProviderSet' && x.id === t.id));
    await c.rpc('turn.start', {thread: t.id, text: 'go', msg: 'batch1'});
    for (let i = 0; i < 2400 && !existsSync(out); i++) await sleep(100);
    assert.equal(readFileSync(out, 'utf8'), 'ok');
    c.ws.close();
} catch (e) {
    console.error('Smoke test logs in', work);
    throw e;
} finally {
    stopHub(h);
}
await new Promise(resolve => h.proc.exitCode !== null || h.proc.signalCode ? resolve() : h.proc.once('exit', resolve));
rmSync(work, {recursive: true, force: true});
console.log('IPC P1-6 batch/optional-delete/split-report and P3-1 import_netlist+place_footprint passed');
