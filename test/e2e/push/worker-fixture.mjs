// Run with Bun and adb reverse tcp:3973 tcp:3973 on an isolated emulator.
// A local data/1 fixture for the real WorkManager job. No "notify" socket frames.
const board = "USB-C power delivery · Rev F";
const thread = "power-review";
const now = Date.now();
const approval = { id:"review-2", state:"open", kind:"approval", question:"Allow the charger footprint change on Rev F?", options:[{id:"yes", label:"Allow"}, {id:"no", label:"Decline"}] };
const pending = [
  ...(process.env.SECOND_APPROVAL ? [{key:"approval-3",thread,title:board,body:"Review the connector pinout before export",kind:"needs_you",ask:"review-3"}] : []),
  {key:"run-1",thread:"firmware",title:"Bootloader recovery",body:"All 38 recovery tests passed.",kind:"done"},
  {key:"approval-2",thread,title:board,body:approval.question,kind:"needs_you",ask:approval.id},
];
Bun.serve({
  hostname:"127.0.0.1", port:3973,
  fetch(req,server) {
    if (server.upgrade(req)) return;
    return Response.json({ok:true});
  },
  websocket:{
    open(ws) { ws.send(JSON.stringify({t:"hello",proto:"data/1",features:["push","notify"],name:"Bench",seq:1})); },
    message(ws,raw) {
      const {id,m,p} = JSON.parse(raw);
      console.log(m,p?.pending,p?.thread);
      const results = {
        "subscribe":{sub:p?.topic==="thread"?2:1},
        "push.state":{keys:pending.map(p=>p.key),pending:p?.pending?pending:[]},
        "projects.list":{projects:[{id:"lab",title:"Hardware",name:"Hardware",updatedAt:now}]},
        "threads.list":{threads:[{id:thread,title:board,project:"lab",state:"working",updatedAt:now},{id:"firmware",title:"Bootloader recovery",project:"lab",state:"completed",updatedAt:now}]},
        "thread.entries":{entries:[{id:"msg",kind:"assistant",text:"I checked the pad spacing and the courtyard. The new package fits.",at:now-6000},{id:"review-2",kind:"ask",ask:approval,at:now},...(process.env.SECOND_APPROVAL ? [{id:"review-3",kind:"ask",ask:{...approval,id:"review-3",question:"Review the connector pinout before export"},at:now+1}] : [])]}
      };
      ws.send(JSON.stringify({t:"reply",id,ok:true,result:results[m]??{}}));
    }
  }
});
