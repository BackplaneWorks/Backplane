// bun test/phone/streamer-hub.ts [port]. Synthetic data only, loopback only.
// Switch all connected phones with POST /on or /off. A phone can also
// drive the switch itself via Settings > General.
const port = Number(process.argv[2] || 4871);
const now = Date.now();
const project = {id:'p1', title:'Aurora', root:'/home/alex/Aurora', updatedAt:now, threadCount:3, waiting:0};
const threads = ['Review power rails with alex@example.org', 'Check lab.tail7.ts.net:3901', 'Inspect /home/alex/Aurora/layout'].map((title,i) =>
  ({id:'t'+(i+1),project:'p1',title,state:'idle',updatedAt:now-60000*i,pinned:false,settled:false,archived:false,provider:'claude',model:'stand-in',preview:'alex@example.org',waiting:0}));
const entries = [
  'Review the input stage in /home/alex/Aurora and send the results to alex@example.org.',
  'The 3.3 V rail looks good. Check the output capacitor on lab.tail7.ts.net (100.66.2.3:3800).',
  'The test credential is Bearer sk-test-placeholder-123456789.',
  'I found a 10 µF capacitor. Verify the voltage rating before ordering.'
].map((text,i) => ({id:'m'+i,kind:i%2?'assistant':'user',text,at:now+i}));
const inventory = {names:['lab'], users:['alex'], emails:['alex@example.org'], homes:['/home/alex'], labels:[], projects:[{title:'Aurora',folder:'Aurora'}], groups:[]};
let streamer = false;
let sub = 0;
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
    if (req.method==='POST' && ['/on','/off'].includes(path)) change(path==='/on');
    return Response.json({streamer});
  },
  websocket:{
    open(ws) {
      clients.add(ws);
      ws.send(JSON.stringify({t:'hello',proto:'data/1',features:['streamer'],hub:'lab',name:'lab',version:'fixture',epoch:'fixture',now,streamer}));
    },
    close(ws) { clients.delete(ws) },
    message(ws, data) {
      const {id,m,p} = JSON.parse(String(data));
      if (!m) return;
      if (m==='streamer.set') change(p.on);
      const result = ({
        'streamer.set':{on:streamer}, 'privacy.ids':inventory, 'projects.list':{projects:[project]},
        'threads.list':{threads}, 'thread.entries':{thread:threads.find(t=>t.id===p?.thread),entries},
        subscribe:{sub:++sub}, unsubscribe:{}
      } as Record<string,unknown>)[m] ?? {};
      ws.send(JSON.stringify({t:'reply',id,ok:true,result}));
    }
  }
});
