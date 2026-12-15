// Source scripts/lib-bptmp.sh then:
//   node test/kicad_embed/attrs_headless_e2e.mjs HUB_BINARY KICAD_CLI [PORT]
//
// Real headless KiCad IPC smoke test for P1-3 (pad set + symbol attributes) and
// P2-5 (addressable schematic field placement), verifying every mutation survives
// a fresh IPC readback (`find`) after save.
import assert from 'node:assert/strict';
import {copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {client, makeStandins, sleep, startHub, stopHub} from '../perf/lib.mjs';

const [bin, cli, port = '3991'] = process.argv.slice(2);
assert(bin && cli && process.env.BP_TMP && Number(port) >= 3799, 'usage: HUB_BINARY KICAD_CLI [PORT>=3799] with BP_TMP set');

const work = mkdtempSync(resolve(process.env.BP_TMP, 'attrs-e2e-'));
const project = work + '/project';
const board = project + '/ecc83-pp.kicad_pcb';
const sch = project + '/ecc83-pp.kicad_sch';
const standins = work + '/bin';

for (const d of ['project', 'user/.config/kicad', 'user/.cache', 'user/.local/share', 'user/.local/state']) {
    mkdirSync(work + '/' + d, {recursive: true});
}
copyFileSync(new URL('../files/fixtures/plot/ecc83-pp.kicad_pcb', import.meta.url), board);
copyFileSync(new URL('../files/fixtures/plot/ecc83-pp.kicad_sch', import.meta.url), sch);
writeFileSync(project + '/ecc83-pp.kicad_pro', '{}\n');

makeStandins(standins);
writeFileSync(standins + '/claude', String.raw`#!/usr/bin/env python3
import json, sys, os
from pathlib import Path
print(json.dumps(dict(type='system', subtype='init', session_id='attrs-test')), flush=True)
sys.stdin.readline()
cfg = sys.argv[sys.argv.index('--mcp-config') + 1]
url = json.loads(cfg if cfg.lstrip().startswith('{') else Path(cfg).read_text())['mcpServers']['backplane']['url']
print(json.dumps(dict(type='assistant', message=dict(role='assistant', content=[dict(type='text', text='ready')]))), flush=True)
Path(os.environ['ATTRS_URL']).write_text(url)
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
        ATTRS_URL: work + '/url',
    },
});

let c;
try {
    c = await client(h, {});
    c.send('project.add', {path: project});
    const p = await c.until(10000, () => c.seen.find(x => x.$ === 'ProjectCreated'));
    c.send('thread.create', {project: p.id, title: 'attrs', env: 'local'});
    const t = await c.until(10000, () => c.seen.find(x => x.$ === 'ThreadCreated' && x.title === 'attrs'));
    await c.until(10000, () => c.seen.find(x => x.$ === 'ProviderSet' && x.id === t.id));
    await c.rpc('turn.start', {thread: t.id, text: 'go', msg: 'attrs1'});

    let url;
    for (let i = 0; i < 200 && !url; i++) {
        await sleep(100);
        try {
            url = readFileSync(work + '/url', 'utf8');
        } catch {}
    }
    assert(url, 'stand-in did not receive a tool URL');

    let id = 0;
    async function edit(path, ops) {
        const args = {path, ops, show: false, check: false};
        const res = await fetch(url, {
            method: 'POST',
            headers: {'content-type': 'application/json', accept: 'application/json'},
            body: JSON.stringify({jsonrpc: '2.0', method: 'tools/call', id: ++id, params: {name: 'kicad_edit', arguments: args}}),
        });
        const {result} = await res.json();
        assert(!result.isError, JSON.stringify(result));
        return JSON.parse(result.content[0].text);
    }

    // 1. P1-3 board pad `set` + live IPC readback
    const padsBefore = (await edit(board, [{find: {kind: 'pad', limit: 20}}])).results[0].rows;
    const targetPad = padsBefore.find(r => r.ref && r.pad && Array.isArray(r.size));
    assert(targetPad, 'fixture should have at least one pad with size');
    const padKey = `${targetPad.ref}.${targetPad.pad}`;

    const padSetRes = await edit(board, [{
        set: padKey,
        size: [1.4, 2.2],
        shape: 'roundrect',
        roundrect_ratio: 0.25,
        teardrop: true,
        mask_margin: 0.08,
        paste_margin: -0.03,
        net: 'GND',
    }]);
    assert.equal(padSetRes.saved, board, JSON.stringify(padSetRes));

    // Fresh IPC readback via `find`
    const padAfter = (await edit(board, [{find: {kind: 'pad', ref: targetPad.ref, pad: targetPad.pad}}])).results[0].rows[0];
    assert(padAfter, 'pad should still exist on readback');
    assert.deepEqual(padAfter.size, [1.4, 2.2], JSON.stringify(padAfter));
    assert.equal(padAfter.shape, 'roundrect', JSON.stringify(padAfter));
    assert.equal(padAfter.teardrop, true, JSON.stringify(padAfter));
    assert(Math.abs(padAfter.mask_margin - 0.08) < 1e-4, JSON.stringify(padAfter));
    assert(Math.abs(padAfter.paste_margin - (-0.03)) < 1e-4, JSON.stringify(padAfter));
    assert.equal(padAfter.net, 'GND', JSON.stringify(padAfter));

    // 2. P1-3 schematic symbol attributes + P2-5 addressable field placement + live IPC readback
    const symsBefore = (await edit(sch, [{find: {kind: 'symbol', limit: 40}}])).results[0].rows;
    const targetSym = symsBefore.find(r => r.ref && !r.ref.startsWith('#'));
    assert(targetSym, 'fixture should have at least one non-power symbol');

    const schSetRes = await edit(sch, [
        {set: targetSym.ref, dnp: true, in_bom: false, on_board: false, in_pos: false, in_sim: false},
        {set: {ref: targetSym.ref, field: 'Value', at: [105.0, 52.5], rot: 90, visible: false, justify: 'left top'}},
        {move: {ref: targetSym.ref, field: 'Value'}, by: [2.54, 0]},
    ]);
    assert.equal(schSetRes.saved, sch, JSON.stringify(schSetRes));

    // Fresh IPC readback via attribute selector + raw field inspection
    const symFiltered = (await edit(sch, [{
        find: {kind: 'symbol', ref: targetSym.ref, dnp: true, in_bom: false, on_board: false, in_pos: false, in_sim: false},
    }])).results[0].rows;
    assert.equal(symFiltered.length, 1, JSON.stringify(symFiltered));

    const symRaw = (await edit(sch, [{find: {kind: 'symbol', ref: targetSym.ref, raw: true}}])).results[0].rows[0];
    const vf = symRaw.value_field;
    assert(vf && vf.text, JSON.stringify(symRaw));
    const vx = Number(vf.text.position?.x_nm || 0) / 1e6;
    const vy = Number(vf.text.position?.y_nm || 0) / 1e6;
    assert(Math.abs(vx - 107.54) < 0.01 && Math.abs(vy - 52.5) < 0.01, `expected Value at [107.54, 52.5], got [${vx}, ${vy}]`);
    // Proto3 omits false booleans; SchematicField.visible === false serializes as absent/false.
    assert.equal(Boolean(vf.visible), false, JSON.stringify(vf));
    assert.equal(Boolean(vf.allow_auto_place), false, JSON.stringify(vf));
    assert.equal(vf.text.attributes?.horizontal_alignment, 'HA_LEFT', JSON.stringify(vf));
    assert.equal(vf.text.attributes?.vertical_alignment, 'VA_TOP', JSON.stringify(vf));
    assert.equal(Number(vf.text.attributes?.angle?.value_degrees || 0), 90, JSON.stringify(vf));

    // Also confirm saved `.kicad_sch` on disk has `(at 107.54 52.5 90)` and `(hide yes)`.
    const schText = readFileSync(sch, 'utf8');
    assert(schText.includes('(at 107.54 52.5 90)'), 'saved schematic should contain moved/rotated Value field');
    assert(schText.includes('(hide yes)'), 'saved schematic should persist hidden Value field');
    assert(schText.includes('(do_not_autoplace yes)'), 'saved schematic should disable autoplace on moved Value field');

    console.log('PASS P1-3 pad set, P1-3 symbol attributes, and P2-5 schematic field placement verified via live IPC readback');
} catch (e) {
    console.error('Logs in', work);
    throw e;
} finally {
    c?.ws.close();
    stopHub(h);
}
await new Promise(done => (h.proc.exitCode !== null || h.proc.signalCode ? done() : h.proc.once('exit', done)));
rmSync(work, {recursive: true, force: true});
