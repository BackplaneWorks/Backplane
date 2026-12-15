// Linux, local test hub only. Source scripts/lib-bptmp.sh, then run
// node test/kicad_embed/graphics_headless_e2e.mjs HUB_BINARY KICAD_CLI [PORT]
import assert from 'node:assert/strict';
import {existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {startHub, stopHub, client, makeStandins, sleep} from '../perf/lib.mjs';

const [bin, cli, port = '3987'] = process.argv.slice(2);
assert(bin && cli && process.env.BP_TMP && Number(port) >= 3799);
const work = mkdtempSync(resolve(process.env.BP_TMP, 'graphics-'));
const project = work + '/project';
const standins = work + '/bin';
const out = work + '/result';
for (const dir of ['project', 'user/.cache', 'user/.config/kicad', 'user/.local/share', 'user/.local/state'])
    mkdirSync(work + '/' + dir, {recursive:true});
makeStandins(standins);
writeFileSync(standins + '/claude', String.raw`#!/usr/bin/env python3
import json, os, sys, traceback, urllib.request
from pathlib import Path
if "--mcp-config" not in sys.argv: sys.exit(0)
def say(obj):
    print(json.dumps(obj), flush=True)
say({'type':'system', 'subtype':'init', 'session_id':'graphics-standin'})
sys.stdin.readline()
out = Path(os.environ['GRAPHICS_OUT'])
try:
    cfg = sys.argv[sys.argv.index('--mcp-config')+1]
    url = json.loads(cfg if cfg.lstrip().startswith('{') else Path(cfg).read_text())['mcpServers']['backplane']['url']
    calls = []
    def edit(ext, ops, create=False):
        path = str(out.parent / 'project' / 'boards' / 'demo' / ('demo.kicad_' + ext))
        args = {'path':path, 'ops':ops, 'create':create, 'show':False}
        req = {'jsonrpc':'2.0', 'id':len(calls)+1, 'method':'tools/call', 'params':{'name':'kicad_edit','arguments':args}}
        request = urllib.request.Request(url,json.dumps(req).encode(),{'content-type':'application/json','accept':'application/json'})
        res = json.load(urllib.request.urlopen(request,timeout=120))['result']
        assert not res.get('isError'), res
        response = json.loads(res['content'][0]['text'])
        calls.append(response)
        return response['results']
    note = {'text':{'text':'note','at':[25,25],'size':1,'justify':'left'}}
    edge = {'shape':{'type':'rounded_rect','from':[20,20],'to':[50,40],'radius':2,'layer':'Edge.Cuts'}}
    edit('pcb',[{'add':[edge,note]}],True)
    shape = {'kind':'shape','layer':'Edge.Cuts'}
    row, = edit('pcb',[{'find':shape}])[0]['rows']
    assert row['shape_type']=='rounded_rect' and row['radius']==2 and isinstance(row['id'],str) and row['id'], row
    sel = {'kind':'shape','id':[row['id']]}
    edit('pcb',[{'set':sel,'width':0.15}])
    assert edit('pcb',[{'find':sel}])[0]['rows'][0]['width']==0.15
    edit('sch',[{'add':[note]}],True)
    for ext in ('pcb','sch'):
        text, = edit(ext,[{'find':{'kind':'text','text':'note'}}])[0]['rows']
        assert isinstance(text['id'],str) and text['id'], text
        sel = {'kind':'text','id':text['id']}
        edit(ext,[{'set':sel,'text':'after','at':[30,30]}])
        changed, = edit(ext,[{'find':sel}])[0]['rows']
        assert changed['text']=='after' and changed['at']==[30,30], changed
        edit(ext,[{'delete':sel}])
        assert not edit(ext,[{'find':sel}])[0]['rows']
    status = edit('sch',[{'reload_library':'Device'}])[0]
    assert status['scope']=='LTS_GLOBAL' and status['code']=='LCS_OK', status
    result = 'ok'
except Exception:
    result = traceback.format_exc()
out.with_suffix('.tmp').write_text(result)
out.with_suffix('.tmp').rename(out)
say({'type':'result','subtype':'success','is_error':False,'result':'done','session_id':'graphics-standin'})
for _ in sys.stdin: pass
`);
const user = work + '/user';
const h = await startHub({bin:resolve(bin), home:work+'/home', port:Number(port), standins, log:work+'/hub.log',
    extraEnv:{HOME:user, XDG_CONFIG_HOME:user+'/.config', XDG_CACHE_HOME:user+'/.cache',
        XDG_DATA_HOME:user+'/.local/share', XDG_STATE_HOME:user+'/.local/state',
        KICAD_CONFIG_HOME:user+'/.config/kicad', BACKPLANE_KICAD_CLI:resolve(cli),
        BACKPLANE_KIPC_BIN:'', GRAPHICS_OUT:out}});
try {
    const c = await client(h,{});
    c.send('project.add',{path:project});
    const p = await c.until(10000,()=>c.seen.find(x=>x.$==='ProjectCreated'));
    c.send('thread.create',{project:p.id,title:'graphics',env:'local'});
    const t = await c.until(10000,()=>c.seen.find(x=>x.$==='ThreadCreated' && x.title==='graphics'));
    await c.until(10000,()=>c.seen.find(x=>x.$==='ProviderSet' && x.id===t.id));
    await c.rpc('turn.start',{thread:t.id,text:'go',msg:'graphics1'});
    for (let i=0; i<2400 && !existsSync(out); i++) await sleep(100);
    assert.equal(readFileSync(out,'utf8'),'ok');
    c.ws.close();
} catch (e) {
    console.error('Smoke test logs in',work);
    throw e;
} finally {
    stopHub(h);
}
await new Promise(resolve => h.proc.exitCode !== null || h.proc.signalCode ? resolve() : h.proc.once('exit',resolve));
rmSync(work,{recursive:true,force:true});
console.log('IPC graphics, text and global reload passed');
