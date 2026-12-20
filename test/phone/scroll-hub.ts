// bun test/phone/scroll-hub.ts [port]. Synthetic data/1 on loopback only.
// POST /release to deliver the first older page, /auto for later fling
// tests, /image for buffered image replies, /stream for twenty updates of a visible entry.
import { readFileSync } from "node:fs";
const image = readFileSync(new URL("../mobile/pic.png", import.meta.url)).toString("base64");
const web = process.argv.includes("--web");
const now = Date.now();
const project = {id:"p1",title:"Aurora",root:"/project/Aurora",updatedAt:now,threadCount:1,waiting:0};
const thread = {id:"t1",project:"p1",title:"Power rail review",state:"idle",updatedAt:now,pinned:false,settled:false,
  archived:false,provider:"claude",model:"stand-in",preview:"Review",waiting:0};
const rows = Array.from({length:1200}, (_,i) => {
  const n = Math.floor(i/4)+1, kind = ["user","tool","tool","assistant"][i%4];
  const path = "/project/Aurora/scope-"+n+".png";
  const pic = n%3 === 2;
  const block = n%2 ? "| Pin | Net |\n| --- | --- |\n| 1 | REF |\n| 2 | GND |\n\n```rust\nfn route(n: u32) -> u32 {\n    n.saturating_sub(1)\n}\n```" :
    "```diff\n- limit = 120\n+ limit = 160\n```";
  const wide = web ? "| Pin | Voltage | Source | Tolerance | Destination |\n| --- | --- | --- | --- | --- |\n| REF | 3.3 V | U1 | 2% | Probe |\n\n```rust\nlet measured_current_milliamps = read_power_monitor(channel, sample_duration_ms, reference_voltage);\n```" : block;
  const text = kind === "user" ? "Check channel "+n : kind === "tool" ? "Read schematic" :
    "### Channel "+n+"\n\n**Current limit** adjusted after review.\n\n"+wide+(pic?"\n\n"+path:"");
  return {id:"m"+i,kind,text,at:now-(1200-i)*1000,live:false,label:kind==="tool"?"Read schematic":"",
    images:kind==="assistant"&&pic?[path]:[]};
});
const clients = new Set<Bun.ServerWebSocket<unknown>>();
const pages: (()=>void)[] = [], images: (()=>void)[] = [];
let auto=web, loaded=web, sub=0, delivered=0, deltas=0, decoded=0;
function push(k:string, fields:object) {
  for (const ws of clients) ws.send(JSON.stringify({t:"d",k,thread:"t1",...fields}));
}
Bun.serve({
  hostname:"127.0.0.1",port:Number(process.argv[2]||4891),
  fetch(req,server) {
    if (server.upgrade(req)) return;
    const file = new URL(req.url).pathname;
    if (web && (file === "/" || /^\/assets\/[a-z0-9_.-]+$/i.test(file))) {
      return new Response(Bun.file(new URL("../../web/dist" + (file === "/" ? "/index.html" : file), import.meta.url)));
    }
    if (req.method==="POST") switch (new URL(req.url).pathname) {
      case "/auto": auto=true; // fall through
      case "/release": pages.splice(0).forEach(send=>send()); break;
      case "/image": loaded=true; images.splice(0).forEach(send=>send()); break;
      case "/stream": {
        const entry = {id:"tail"+Date.now(),kind:"assistant",text:"**Sweep results**",at:Date.now(),live:false};
        push("entry",{entry});
        let i=0;
        const timer=setInterval(()=>{
          // Both phone apps deliberately hide provisional live text. Grow
          // the same posted row via entry updates to exercise visible layout.
          entry.text += "\n\nTrace "+(++i)+" · 3.3 V within limits";
          push("entry",{entry});
          deltas++;
          if(i===20) clearInterval(timer);
        },180);
      }
    }
    return Response.json({pages:pages.length,images:images.length,delivered,deltas,decoded,clients:clients.size});
  },
  websocket: {
    open(ws) {
      clients.add(ws);
      ws.send(JSON.stringify({t:"hello",proto:"data/1",features:["replyImages"],home:{kind:"local",id:"lab",name:"lab",online:true},
        hub:"lab",name:"lab",version:"fixture",epoch:"fixture",now}));
    },
    close(ws){clients.delete(ws)},
    message(ws,data) {
      const {m,p,id}=JSON.parse(String(data));
      if(!m) return;
      const send=(result:object)=>ws.send(JSON.stringify({t:"reply",id,ok:true,result}));
      if(m==="thread.entries") {
        const end=Number(p.before||rows.length), start=Math.max(0,end-(p.before?40:16));
        const deliver=()=>{ if(p.before) delivered++; console.log(Date.now(),"page",start,end); send({thread,entries:rows.slice(start,end),next:start?String(start):null}) };
        if(!p.before) deliver(); else if(auto) setTimeout(deliver,100); else pages.push(deliver);
      } else if(m==="message.image") {
        const deliver=()=>{decoded++; console.log(Date.now(),"image",p.entry); send({mime:"image/png",data:image})};
        if(loaded) deliver(); else images.push(deliver);
      } else send(({"threads.list":{threads:[thread]},"projects.list":{projects:[project]},subscribe:{sub:++sub},
        "push.state":{pending:[],keys:[]}, "thread.queue":{rows:[]}} as Record<string,object>)[m]||{});
    }
  }
});
