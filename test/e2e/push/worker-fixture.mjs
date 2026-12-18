// Run with Bun and adb reverse tcp:3973 tcp:3973 on an isolated emulator.
// A local data/1 fixture for the real WorkManager job. No "notify" socket frames.
// POST /next for overlapping approvals, POST /resolve to close the connector ask.
const board = "USB-C power delivery · Rev F / charger and connector validation";
const thread = "power-review";
const now = Date.now();
const options = [{id:"yes", label:"Allow"}, {id:"no", label:"Decline"}];
const charger = {id:"review-2", state:"open", kind:"approval", question:"Allow the charger footprint change on Rev F?", options};
const connector = {...charger, id:"review-3", question:"Review the connector pinout before export. The shield tabs now connect to chassis ground on both sides of J4."};
const notice = ask => ({key:"approval-"+ask.id, thread, title:board, body:ask.question, quick:ask===charger?"Edit: "+charger.question:"", kind:"needs_you", ask:ask.id});
const askRow = (ask, offset) => ({id:"card-"+ask.id, kind:"ask", ask, at:now+offset});
const history = Array.from({length:24}, (_,i)=>({
  id:"rail-"+i, kind:"assistant", text:"Checked connector pad "+(i+1)+" against the board netlist and the updated drawing. No mismatch found.", at:now+i+2
}));
let second = !!process.env.SECOND_APPROVAL;
Bun.serve({
  hostname:"127.0.0.1", port:3973,
  fetch(req,server) {
    if (server.upgrade(req)) return;
    if (req.method === "POST") {
      if (new URL(req.url).pathname === "/next") second = true;
      if (new URL(req.url).pathname === "/resolve") second = false;
    }
    return Response.json({ok:true});
  },
  websocket:{
    open(ws) { ws.send(JSON.stringify({t:"hello",proto:"data/1",features:["push","notify"],name:"Bench",seq:1})); },
    message(ws,raw) {
      const {id,m,p} = JSON.parse(raw);
      console.log(m,p?.pending,p?.thread,p?.ask,p?.answer);
      const pending = [
        {key:"run-1",thread:"firmware",title:"Bootloader recovery",body:"All 38 recovery tests passed.",kind:"done"},
        ...(second ? [{key:"run-2",thread:"sensor",title:"Sensor board",body:"Manufacturing files are ready for review.",kind:"done"}] : []),
        ...(charger.state === "open" ? [notice(charger)] : []),
        ...(second ? [notice(connector)] : []),
      ];
      const entries = [
        {id:"msg",kind:"assistant",text:"I checked the pad spacing and the courtyard. The new package fits.",at:now-6000},
        ...(second ? [askRow(connector,1),...history] : []), askRow(charger,27)
      ];
      if (m === "ask.answer" && p.ask === charger.id) charger.state = "answered";
      const results = {
        "subscribe":{sub:p?.topic==="thread"?2:1},
        "push.state":{keys:pending.map(row=>row.key),pending:p?.pending?pending:[]},
        "projects.list":{projects:[{id:"lab",title:"Hardware",name:"Hardware",updatedAt:now}]},
        "threads.list":{threads:[{id:thread,title:board,project:"lab",state:"working",updatedAt:now},{id:"firmware",title:"Bootloader recovery",project:"lab",state:"completed",updatedAt:now}]},
        "thread.entries":{entries}
      };
      ws.send(JSON.stringify({t:"reply",id,ok:true,result:results[m]??{}}));
    }
  }
});
