// A fixture hub for the Android size matrix (android.py): the Rust hub on a temp home, stand-in agents, a seeded project, threads, bots and a room.
//   bun test/e2e/layout/android-fixture.mjs --hub-bin PATH --root DIR --port N [--threads 6]
// Prints one JSON line {url, token, tokenFile, threads, project} when ready; stops on SIGTERM. Run from the repo root.
import {startFixtureHub} from '../lib/hubfx.mjs';import {writeFileSync} from 'node:fs';
const arg=(k,d)=>{const i=process.argv.indexOf('--'+k);return i>=0?process.argv[i+1]:d};
const fx=await startFixtureHub({bin:arg('hub-bin'),root:arg('root'),port:Number(arg('port',3871)),seedTurns:false,threads:0,extraEnv:{TZ:'Etc/UTC',BACKPLANE_NAME:'Fixture Hub'}});
// On a fresh home the first minute tick would retire the two-bot fixture room as a legacy exchange.
// Seed after provider setup, checking replies: an early fire-and-forget turn can leave an empty thread.
try {
  const call=async(m,p)=>{
    const r=await fx.client.rpc(m,p,10000);
    if(!r?.o?.ok) throw Error(m+' refused: '+(r?.o?.error||'no reply'));
    return r.o;
  };
  await call('setting.set',{key:'rooms.life',value:'1'});
  // Creating threads in the same second as bots can alias their IDs. The shared
  // fixture has already created both bots and waited for their events here.
  const ids=new Set(fx.client.seen.filter(e=>e.$==='ThreadCreated').map(e=>e.id));
  for(let i=0;i<Number(arg('threads',6));i++){
    const {thread}=await call('thread.create',{project:fx.state.project,title:'e2e thread '+i,env:'local'});
    if(!thread||ids.has(thread)) throw Error('missing or duplicate fixture thread '+i);
    ids.add(thread);
    fx.state.threads.push(thread);
  }
  for(const thread of fx.state.threads){
    await call('thread.provider',{thread,provider:'claude'});
    await call('turn.start',{thread,text:'zqshort seed history'});
  }
  if(!await fx.client.until(60000,()=>fx.state.threads.every(t=>fx.client.seen.some(e=>e.$==='TurnChanged'&&e.thread===t&&e.state==='completed'))))
    throw Error('stand-in seed turns did not complete');
} catch(e) { await fx.stop(); throw e; }
const out={url:fx.state.url,token:fx.state.token,tokenFile:fx.state.root+'/home/token',threads:fx.state.threads,project:fx.state.project};
writeFileSync(arg('root')+'/fixture.json',JSON.stringify(out));console.log(JSON.stringify(out));
process.on('SIGTERM',async()=>{await fx.stop();process.exit(0)});await new Promise(()=>{});
