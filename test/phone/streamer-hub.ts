// bun test/phone/streamer-hub.ts [port]. Synthetic data only, loopback only.
// Switch all connected phones with POST /on or /off. A phone can also
// drive the switch itself via Settings > General.
const port = Number(process.argv[2] || 4871);
const now = Date.now();
const project = {id:'p1', title:'Aurora', root:'/home/alex/Aurora', updatedAt:now, threadCount:3, waiting:0};
const threads = ['Review power rails with alex@example.org', 'Check lab.tail7.ts.net:3901', 'Inspect /home/alex/Aurora/layout'].map((title,i) =>
  ({id:'t'+(i+1),project:'p1',title,state:'idle',updatedAt:now-60000*i,pinned:false,settled:false,archived:false,provider:'claude',model:'stand-in',preview:'alex@example.org',waiting:0}));
const entries = [
  'Check /home/alex/Aurora on lab.tail7.ts.net with alex@example.org.',
  'The 3.3 V rail looks good. Check the output capacitor on lab.tail7.ts.net (100.66.2.3:3800).',
  'The test credential is Bearer sk-test-placeholder-123456789.',
  'I found a 10 µF capacitor. Verify the voltage rating before ordering.'
].map((text,i) => ({id:'m'+i,kind:i%2?'assistant':'user',text,at:now+i}));
const inventory = {names:['lab'], users:['alex'], emails:['alex@example.org'], homes:['/home/alex'], labels:['Studio'], projects:[{title:'Aurora',folder:'Aurora'}], groups:[]};
// Version 1 QR encoding only the synthetic pairing code ABC123.
const qr = [
  '111111100101101111111',
  '100000100111001000001',
  '101110101101101011101',
  '101110100101001011101',
  '101110100010101011101',
  '100000100000101000001',
  '111111101010101111111',
  '000000001101100000000',
  '111011111111011000100',
  '111000000110001000000',
  '010101100100100010110',
  '101001011110001001010',
  '010110110010101011010',
  '000000001101010101100',
  '111111101001011100001',
  '100000101001110111001',
  '101110101011011101101',
  '101110100100001100010',
  '101110101010100011001',
  '100000101010001100011',
  '111111101100101010101'
];
const accounts = [{id:'account1',provider:'claude',label:'Studio',email:'alex@example.org',state:'Connected',line:'Signed in',tone:'ok',limits:'',hold:''}];
const rows = [
  {label:'This computer',note:'lab.tail7.ts.net (100.66.2.3)'},
  {label:'Pair a device',note:'Pairing code: ABC123',qr,qrnote:'ABC123'}
];
let streamer = false;
let sub = 0;
let samples = 0;
const renderFixture = port === 4897;
const recoveryFixture = port === 49273;
const retries = { board: 0, schematic: 0 };
// One CBOR chunk, either a dangling index or a complete shape.
function picture(key: string, good: boolean) {
  function text(s: string) {
    const b = [...Buffer.from(s)];
    return [...(b.length < 24 ? [96 + b.length] : [120, b.length]), ...b];
  }
  return Uint8Array.from([
    0xa6, 1, ...text("plot"), 24, 31, ...text(key), ...text("plotId"), ...text(good ? "full" : "bad"),
    ...text("box"), 132, 0, 0, 25, 3, 232, 25, 3, 232, ...text("base"), ...text(key),
    ...text("cs"), 129, ...(good ? [0xa2, ...text("l"), 1, ...text("d"), 0x40] : [0]),
  ]);
}
const image = '/blob/' + 'a'.repeat(64);
function capture(p: any) {
  switch (p.action) {
    case 'status': return {phase:'ready',modes:['pathtrace','deferred'],shots:['hero','top'],hdris:['']};
    case 'start':
      if (p.pcb !== 'demo.kicad_pcb' || p.mode !== 'pathtrace' || !p.high) return {phase:'failed'};
      samples = 0;
      return {phase:'prepare',job:'fixture'};
    case 'poll': return ++samples <= 5 ? {phase:'samples',step:samples,total:5} : {phase:'done',blob:image};
    default: return {phase:'cancelled'};
  }
}
const clients = new Set<any>();
function change(on:boolean) {
  streamer=on;
  for (const ws of clients) ws.send(JSON.stringify({t:'streamer',on}));
}
Bun.serve({
  port, hostname:'127.0.0.1',
  fetch(req, server) {
    if (server.upgrade(req)) return;
    const path = new URL(req.url).pathname;
    if (recoveryFixture && path === "/recovery") return Response.json(retries);
    if (renderFixture && path===image) return new Response(Bun.file('test/files/fixtures/mesh/glass.iso.png'));
    if (req.method==='POST' && ['/on','/off'].includes(path)) change(path==='/on');
    return Response.json({streamer});
  },
  websocket:{
    open(ws) {
      clients.add(ws);
      ws.send(JSON.stringify({t:'hello',proto:'data/1',features:[...(renderFixture || recoveryFixture ? ['viewers','blobs'] : []),'streamer','accounts','machines','search'],home:{kind:'local',id:'lab',name:'lab',online:true},hub:'lab',name:'lab',version:'fixture',epoch:'fixture',now,streamer}));
    },
    close(ws) { clients.delete(ws) },
    message(ws, data) {
      const {id,m,p} = JSON.parse(String(data));
      if (!m) return;
      if (recoveryFixture && m === "viewer.watch" && p.kind) {
        const kind = p.kind === "board" ? "board" : "schematic";
        const key = (kind === "board" ? "0" : "1") + "|" + project.root + "|" + (p.path || "");
        retries[kind] = 0;
        ws.send(picture(key, false)); // broken picture before the watch reply
        ws.send(JSON.stringify({t:"reply", id, ok:true, result:{root:project.root, keys:[key]}}));
        return;
      }
      if (recoveryFixture && m === "viewer.resync") {
        const kind = p.key.startsWith("1|") ? "schematic" : "board";
        const n = ++retries[kind];
        ws.send(JSON.stringify({t:"reply", id, ok:true, result:{subscribed:true}}));
        ws.send(picture(p.key, kind === "schematic" || n >= 2)); // Board needs a tap
        return;
      }
      if (m==='streamer.set') change(p.on);
      // Exercise delayed pre-toggle notification data, deliberately unmasked.
      const pending = m==='push.state' && p?.pending && streamer ? [{
        key:'delayed-'+Date.now(),title:threads[0].title,thread:'t1',body:entries[0].text,
        quick:'Allow /home/alex/Aurora on lab.tail7.ts.net?',kind:'needs_you',ask:'fixture',sound:false
      }] : [];

      const result = renderFixture && m === 'sexcrandr.pane' ? capture(p) : ({
        'viewer.files':recoveryFixture ? {root:project.root,pcb:'demo.kicad_pcb',sch:'demo.kicad_sch'} : renderFixture ? {root:project.root,pcb:'demo.kicad_pcb',sexcrandr:true} : {},
        'push.state':{pending,keys:pending.map(row=>row.key)}, 'streamer.set':{on:streamer}, 'privacy.ids':inventory, 'projects.list':{projects:[project]},
        'threads.list':{threads}, 'thread.entries':{thread:threads.find(t=>t.id===p?.thread),entries},
        'accounts.page':{providers:[{provider:'claude',title:'Claude',add:'Add account',accounts}],error:'',note:''},
        'machines.page':{rows,busy:false},
        subscribe:{sub:++sub}, unsubscribe:{}
      } as Record<string,unknown>)[m] ?? {};
      const reply = JSON.stringify({t:'reply',id,ok:true,result});
      if (pending.length) {
        setTimeout(() => {
          ws.send(reply);
          console.log('pending notification delivered to catch-up worker');
        }, 4500);
      } else ws.send(reply);
    }
  }
});
