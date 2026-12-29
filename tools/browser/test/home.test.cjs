'use strict';
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs'),vm=require('node:vm');
const {stripTypeScriptTypes}=require('node:module');
const source=fs.readFileSync(require.resolve('../src/main.ts'),'utf8');

// Exercise the actual handlers with a controlled page. No external site,
// helper profile, timers or native browser are needed for lifecycle races.
function fixture({existing=false,goto=async()=>{},shotNow=async()=>{}}={}){
 const owners=new Map(),homeStarted=new Set(),calls=[];
 const ownerFor=name=>{
  if(!owners.has(name))owners.set(name,{tabs:existing?[{}]:[],opening:null,homeOpening:null,shot:{fast:0,lease:null,gen:0,still:{reset(){},cancel(){},markSharp(){}}}});
  return owners.get(name);
 };
 const context={owners,homeStarted,ownerFor,performance:{now:()=>1},switching:null,engine:'chrome',
  CEF_INPUT:new Set(),normalizeUrl:url=>url,timeoutOf:()=>15000,
  blankPage:url=>url==="about:blank",
  ensurePage:async name=>{const o=ownerFor(name);if(o.active)return o.active;
   const p={url:()=>"about:blank",goto:async url=>{calls.push(url);await goto();}};o.tabs.push(p);o.active=p;return p;},
  tellTabs(){},externalPages:new Set(),sizePage:async()=>{},status:()=>({}),castCheck:async()=>{},castQuiet(){},shotNow,shotFps:()=>30,
  scheduleShot(){},Buffer,setTimeout:()=>1,clearTimeout(){}};
 vm.createContext(context);
 const cast=vm.runInContext('({'+source.slice(source.indexOf('  async cast(a, name) {'),source.indexOf('  async status(_a, name) {'))+'}).cast',context);
 const resize=vm.runInContext('({'+stripTypeScriptTypes('x={'+source.slice(source.indexOf('  async resize(a, name) {'),source.indexOf('\n  },\n',source.indexOf('  async resize(a, name) {'))+5)+'}').slice(3,-1)+'}).resize',context);
 const shotNowSrc=source.slice(source.indexOf('async function shotNow('),source.indexOf('\n// at most JPEG_FPS'));
 const realShotNow=vm.runInContext('(()=>{'+stripTypeScriptTypes(shotNowSrc)+';return shotNow;})()',context);
 const quickSrc=source.slice(source.indexOf('function quick('),source.indexOf('\n// ---- an external CEF'));
 const quick=vm.runInContext('(()=>{'+stripTypeScriptTypes(quickSrc)+';return quick;})()',context);
 const start=source.indexOf('const SHOWING =');
 const dispatch=vm.runInContext(stripTypeScriptTypes(source.slice(start,source.indexOf('\nasync function handle(',start)))+';dispatch',context);
 return{owners,calls,ownerFor,cast,dispatch,resize,realShotNow,quick};
}
const args={ms:2500,homeUrl:'https://www.google.com/'};
const tick=()=>new Promise(resolve=>setImmediate(resolve));

test('a fresh watched Browser opens home once and renewals preserve navigation',async()=>{
 const h=fixture();await h.cast(args,'thread');await h.cast(args,'thread');
 assert.deepEqual(h.calls,[args.homeUrl]);
 h.owners.delete('thread');await h.cast(args,'thread');
 assert.deepEqual(h.calls,[args.homeUrl],'closed owner stays closed');
});
test('watching an existing or opening page never navigates it home',async()=>{
 const h=fixture({existing:true});await h.cast(args,'thread');assert.deepEqual(h.calls,[]);
 const opening=fixture();opening.ownerFor('thread').opening=Promise.resolve();
 await opening.cast(args,'thread');assert.deepEqual(opening.calls,[]);
});
test('a size-only page that navigated before the first lease stays put',async()=>{
 const h=fixture();await h.dispatch('resize',h.resize,size,'thread');
 h.ownerFor('thread').active.url=()=>'https://fab.example/login';
 await h.dispatch('cast',h.cast,args,'thread');
 assert.deepEqual(h.calls,[]);
});
test('a stopped lease does not open a page',async()=>{
 const h=fixture();await h.cast({...args,ms:0},'thread');assert.deepEqual(h.calls,[]);
});
test('an explicit navigation arriving during home load wins after it completes',async()=>{
 let finish;const h=fixture({goto:()=>new Promise(resolve=>{finish=resolve;})});
 const home=h.cast(args,'thread');await tick();
 const requested=h.dispatch('navigate',async()=>{h.calls.push('https://example.com/');},{},'thread');
 assert.deepEqual(h.calls,[args.homeUrl]);finish();await home;await requested;
 assert.deepEqual(h.calls,[args.homeUrl,'https://example.com/']);
});
test('a failed home load does not replay or block later explicit navigation',async()=>{
 let fail;const h=fixture({goto:()=>new Promise((_,reject)=>{fail=reject;})});
 const home=assert.rejects(h.cast(args,'thread'),/offline/);await tick();
 const requested=h.dispatch('navigate',async()=>{h.calls.push('https://example.com/');},{},'thread');
 fail(Error('offline'));await home;await requested;await h.cast(args,'thread');
 assert.deepEqual(h.calls,[args.homeUrl,'https://example.com/']);
});

const size={width:615,height:791};
test('a page made only by a window saying its size gets the start page',async()=>{
 for(const together of [false,true]){
  const h=fixture(),sized=h.dispatch('resize',h.resize,size,'thread');
  if(!together)await sized;
  await h.dispatch('cast',h.cast,args,'thread');await sized;
  await h.dispatch('cast',h.cast,args,'thread');
  assert.deepEqual(h.calls,[args.homeUrl],together?'together':'one after the other');
 }
});
test('a blank page somebody asked for, or worked on, stays',async()=>{
 for(const op of ['navigate','evaluate','click']){
  const h=fixture();await h.dispatch('resize',h.resize,size,'thread');
  await h.dispatch(op,async()=>({}),{},'thread');
  await h.dispatch('cast',h.cast,args,'thread');assert.deepEqual(h.calls,[],op);
 }
 const open=fixture({existing:true});await open.dispatch('resize',open.resize,size,'thread');
 await open.dispatch('cast',open.cast,args,'thread');assert.deepEqual(open.calls,[],'a page that was there');
});
test('the start page waits for a resize that is running, and not for a finished or failed one',async()=>{
 let shot;const h=fixture({shotNow:()=>new Promise(resolve=>{shot=resolve;})});
 const sized=h.dispatch('resize',h.resize,size,'thread');await tick();
 const home=h.dispatch('cast',h.cast,args,'thread');await tick();
 assert.deepEqual(h.calls,[],'the picture of the resize is still being taken');
 shot();await sized;await home;assert.deepEqual(h.calls,[args.homeUrl]);
 const bad=fixture();await assert.rejects(bad.dispatch('resize',bad.resize,{width:0,height:0},'thread'));
 await tick();assert.equal(bad.ownerFor('thread').sizing,undefined);
 await bad.dispatch('cast',bad.cast,args,'thread');assert.deepEqual(bad.calls,[args.homeUrl]);
});

test('shotNow replaces a queued frame and only cancels still refinement on delivery',async()=>{
 const h=fixture();
 const o=h.ownerFor('phone');
 let markedSharp=0,resets=0;
 o.beforePhone={width:1280,height:800,dpr:1};
 o.shot.still={cancel(){},markSharp(){markedSharp++;},reset(){resets++;},onInput(){}};
 // Failed capture must not cancel still refinement.
 o.shot.pending=Buffer.from('blurry');
 o.shot.cdp={send:async()=>null};
 await h.realShotNow('phone');
 assert.equal(markedSharp,0);
 assert.equal(o.shot.pending.toString(),'blurry');
 // Successful capture with unchanged gen replaces queued blurry frame and marks sharp.
 o.shot.cdp={send:async()=>({data:Buffer.from('sharp').toString('base64')})};
 await h.realShotNow('phone');
 assert.equal(markedSharp,1);
 assert.equal(o.shot.pending.toString(),'sharp');
 assert.equal(resets,0);
});

test('overlapping shotNow keeps the newer capture even when the older finishes first',async()=>{
 const h=fixture();
 const o=h.ownerFor('phone');
 const resolvers=[];
 o.shot.cdp={send:()=>new Promise(r=>{resolvers.push(r);})};
 const older=h.realShotNow('phone');
 const newer=h.realShotNow('phone');
 resolvers[0]({data:Buffer.from('older').toString('base64')});
 await older;
 assert.equal(o.shot.pending,undefined);
 resolvers[1]({data:Buffer.from('newer').toString('base64')});
 await newer;
 assert.equal(o.shot.pending.toString(),'newer');
});

test('slow shotNow is discarded after input or resize/restorePhone on the same CDP session',async()=>{
 const h=fixture();
 const o=h.ownerFor('phone');
 let resolveA,resolveB;
 let inputCalls=0;
 o.viewport={width:1280,height:800};o.dpr=1;
 o.beforePhone={width:1280,height:800,dpr:1};
 o.shot.still={cancel(){},markSharp(){},reset(){},onInput(){inputCalls++;}};
 const cdp={send:(method)=>method==='Page.captureScreenshot'?new Promise(r=>{if(!resolveA)resolveA=r;else resolveB=r;}):Promise.resolve({})};
 o.shot.cdp=cdp;
 // In-flight shotNow superseded by user input (quick).
 const p1=h.realShotNow('phone');
 h.quick('phone');
 assert.equal(inputCalls,1);
 o.shot.pending=null;
 resolveA({data:Buffer.from('stale-before-input').toString('base64')});
 await p1;
 assert.equal(o.shot.pending,null);
 // In-flight phone shotNow superseded by restorePhone keeping the same CDP session.
 const p2=h.realShotNow('phone');
 await h.resize({restorePhone:true},'phone');
 o.shot.pending=null;
 resolveB({data:Buffer.from('stale-phone').toString('base64')});
 await p2;
 assert.equal(o.shot.pending,null);
});
