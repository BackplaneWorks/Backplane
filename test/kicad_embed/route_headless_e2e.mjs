// Source scripts/lib-bptmp.sh then node test/kicad_embed/route_headless_e2e.mjs HUB_BINARY KICAD_CLI [PORT]
import assert from 'node:assert/strict';
import {copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {client, makeStandins, sleep, startHub, stopHub} from '../perf/lib.mjs';

const [bin, cli, port='3989'] = process.argv.slice(2);
assert(bin && cli && process.env.BP_TMP && Number(port) >= 3799);
const work = mkdtempSync(resolve(process.env.BP_TMP, 'atomic-route-'));
const project = work + '/project';
const board = project + '/ecc83-pp.kicad_pcb';
const standins = work + '/bin';
for (const d of ['project','user/.config/kicad','user/.cache','user/.local/share','user/.local/state'])
    mkdirSync(work+'/'+d,{recursive:true});
makeStandins(standins);
writeFileSync(standins+'/claude',String.raw`#!/usr/bin/env python3
import json,sys,os
from pathlib import Path
print(json.dumps(dict(type='system',subtype='init',session_id='route-test')),flush=True)
sys.stdin.readline()
cfg=sys.argv[sys.argv.index('--mcp-config')+1]
url=json.loads(cfg if cfg.lstrip().startswith('{') else Path(cfg).read_text())['mcpServers']['backplane']['url']
print(json.dumps(dict(type='assistant',message=dict(role='assistant',content=[dict(type='text',text='ready')]))),flush=True)
Path(os.environ['ROUTE_URL']).write_text(url)
for _ in sys.stdin: pass
`);
const user = work+'/user';
const h = await startHub({bin:resolve(bin),home:work+'/home',port:Number(port),standins,log:work+'/hub.log',
    extraEnv:{HOME:user,XDG_CONFIG_HOME:user+'/.config',XDG_CACHE_HOME:user+'/.cache',
        XDG_DATA_HOME:user+'/.local/share',XDG_STATE_HOME:user+'/.local/state',KICAD_CONFIG_HOME:user+'/.config/kicad',
        BACKPLANE_KICAD_CLI:resolve(cli),BACKPLANE_KIPC_BIN:'',ROUTE_URL:work+'/url'}});
let c;
try {
    c = await client(h,{});
    c.send('project.add',{path:project});
    const p = await c.until(10000,()=>c.seen.find(x=>x.$==='ProjectCreated'));
    c.send('thread.create',{project:p.id,title:'route',env:'local'});
    const t = await c.until(10000,()=>c.seen.find(x=>x.$==='ThreadCreated' && x.title==='route'));
    await c.until(10000,()=>c.seen.find(x=>x.$==='ProviderSet' && x.id===t.id));
    await c.rpc('turn.start',{thread:t.id,text:'go',msg:'route1'});
    let url;
    for (let i=0; i<200 && !url; i++) {
        await sleep(100);
        try {url=readFileSync(work+'/url','utf8')} catch {}
    }
    assert(url,'stand-in did not receive a tool URL');
    let id=0;
    async function edit(op) {
        const args=op ? {path:board,ops:[op],show:false,check:false}
                      : {path:board.replace(/pcb$/, 'sch'),create:true,ops:[],show:false,check:false};
        const res=await fetch(url,{method:'POST',headers:{'content-type':'application/json',accept:'application/json'},
            body:JSON.stringify({jsonrpc:'2.0',method:'tools/call',id:++id,params:{name:'kicad_edit',arguments:args}})});
        const {result}=await res.json();
        assert(!result.isError,JSON.stringify(result));
        const answer=JSON.parse(result.content[0].text);
        if (!op) return;
        assert(!answer.saved,JSON.stringify(answer));
        return answer.results[0];
    }
    await edit();
    copyFileSync(new URL('../files/fixtures/plot/ecc83-pp.kicad_pcb',import.meta.url),board);
    const original = readFileSync(board);
    const net='Net-(P3-P1)';
    const ids=async()=> (await edit({find:{kind:'track',net}})).rows.map(r=>r.id).sort();
    const before=await ids();
    assert(before.length>0);
    const route=await edit({route:net,budget:0,ripup:true,atomic:true});
    assert.equal(route.applied,false);
    assert.equal(route.would_change[0].ripup>=before.length,true);
    assert.deepEqual(await ids(),before);
    const cut=await edit({corridor:{from:[140,99],to:[140,100],layer:'B.Cu',net:'GND',width:0.1,gap:0.1}});
    assert(cut.flanks.some(f=>f && before.includes(f.id)),JSON.stringify(cut));
    assert.deepEqual(readFileSync(board),original);
    console.log('PASS atomic ripup and corridor preserved board bytes and track KIIDs');
} catch(e) {
    console.error('Logs in',work);
    throw e;
} finally {
    c?.ws.close();
    stopHub(h);
}
await new Promise(done=>h.proc.exitCode!==null || h.proc.signalCode ? done() : h.proc.once('exit',done));
rmSync(work,{recursive:true,force:true});
