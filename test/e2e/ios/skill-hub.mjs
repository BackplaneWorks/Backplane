// bun test/e2e/ios/skill-hub.mjs HUB_BIN OUT PORT: a private hub on a temp home for the iOS pills (UITests/SkillPillTests.swift, skill-pills.sh): a
// project (`Rocket lab`) whose folder has the skill `pdf-tools` (.claude/skills, which the thread's Claude loads itself), the skill `house-notes` in its
// .agents/skills (Claude is told to read its file) and a thread (t5) whose first message names both and `$made-up-skill`, which is no skill. For the
// other sigils: a second thread (t6, `Fix the lag`), the bot Pip with its chat (tc) and the room `bringup`; t5's second message names each of them, the
// project, the model `&claude/opus` and `@ghost`, which names nothing (a `~machine` needs a linked machine: not seeded). Writes OUT/state.json {url, token, pid} and stays up (f-ctl.mjs beside it, as for copy-hub.mjs).
// Stand-in agents only (lib/standin_rows.py); HOME is the temp home.
import {spawn} from 'node:child_process';
import {mkdirSync,rmSync,writeFileSync,readFileSync,chmodSync,copyFileSync,openSync} from 'node:fs';
const [BIN,OUT,PORT]=process.argv.slice(2);const sleep=ms=>new Promise(r=>setTimeout(r,ms));
rmSync(OUT,{recursive:true,force:true});for(const d of ['home','proj','bin'])mkdirSync(`${OUT}/${d}`,{recursive:true});
const HERE=new URL('.',import.meta.url).pathname;
copyFileSync(HERE+'../lib/standin_rows.py',OUT+'/bin/claude');chmodSync(OUT+'/bin/claude',0o755);for(const n of['codex','grok','muse','opencode']){writeFileSync(`${OUT}/bin/${n}`,'#!/bin/sh\nexit 1\n');chmodSync(`${OUT}/bin/${n}`,0o755)}
writeFileSync(OUT+'/proj/readme.txt','skill pills fixture\n');
const skill=(dir,name,desc)=>{mkdirSync(`${dir}/${name}`,{recursive:true});writeFileSync(`${dir}/${name}/SKILL.md`,`---\nname: ${name}\ndescription: ${desc}\n---\n\n# ${name}\n`)};
skill(OUT+'/proj/.claude/skills','pdf-tools','Read, split, merge and fill PDF files.');
skill(OUT+'/proj/.agents/skills','house-notes','Keep release notes in the house style.');
const now=Math.floor(Date.now()/1000);
const th=(id,project,title,at)=>({$:'ThreadCreated',id,project,title,env:'local',branch:'',worktree:'',provider:'claude',model:'',at});
const seed=[{$:'ProjectCreated',id:'p1',title:'Rocket lab',root:OUT+'/proj',at:now},
  th('t5','p1','Skill pills',now+1),
  {$:'MessagePosted',thread:'t5',msg:'sp0',role:'user',text:'$pdf-tools first, then $made-up-skill and $house-notes for the notes. $HOME stays as it is, and $pdf-tools again.',at:now+1},
  {$:'MessagePosted',thread:'t5',msg:'sp1',role:'assistant',text:'Done.',at:now+2},
  th('t6','p1','Fix the lag',now+3),{$:'MessagePosted',thread:'t6',msg:'sl0',role:'user',text:'zqlag the list scrolls slowly',at:now+3},
  {$:'MessagePosted',thread:'t6',msg:'sl1',role:'assistant',text:'Looking at the list.',at:now+4},
  th('tc','','Pip',now+5),{$:'BotSet',id:'b2',name:'Pip',thread:'tc',look:3,persona:'',at:now+5},
  {$:'MessagePosted',thread:'tc',msg:'sb0',role:'assistant',text:'zqpip here.',at:now+5},
  {$:'RoomSet',id:'r1',name:'bringup',members:'b2',at:now+6},{$:'RoomPosted',id:'rp1',room:'r1',from:'Pip',text:'zqroom is open.',hop:0,at:now+6},
  {$:'MessagePosted',thread:'t5',msg:'sp2',role:'user',text:'See >fix-the-lag in %rocket-lab, ask @pip in #bringup with &claude/opus, not @ghost. Use $pdf-tools.',at:now+7},
  {$:'MessagePosted',thread:'t5',msg:'sp3',role:'assistant',text:'Noted.',at:now+8},
  {$:'SettingSet',key:'onboard.done',value:'1',at:now+9}];
writeFileSync(OUT+'/home/events.jsonl',seed.map(e=>JSON.stringify(e)+'\n').join(''));
const env={...process.env,BACKPLANE_AGENTS:OUT+'/bin',PATH:`${OUT}/bin:${process.env.PATH}`,BACKPLANE_NO_UPDATE:'1',SHELL:'/bin/bash',FAKE_LOG:OUT+'/fake.log',FAKE_SECS:'600',HOME:OUT+'/home'};
delete env.DISPLAY;delete env.WAYLAND_DISPLAY;delete env.CODEX_HOME;
const out=openSync(OUT+'/hub.log','a');const hub=spawn(BIN,['--home',OUT+'/home','--port',PORT,'--host','127.0.0.1','--no-tailscale','--foreground'],{env,stdio:['ignore',out,out],cwd:OUT+'/proj'});
for(let i=0;i<300;i++){try{if((await fetch(`http://127.0.0.1:${PORT}/hello`)).status===200)break}catch{}await sleep(100)}
const token=readFileSync(OUT+'/home/token','utf8').trim();
writeFileSync(OUT+'/state.json',JSON.stringify({url:`http://127.0.0.1:${PORT}`,token,pid:hub.pid}));console.log(JSON.stringify({url:`http://127.0.0.1:${PORT}`,pid:hub.pid}));
process.on('SIGTERM',()=>{hub.kill();process.exit(0)});setInterval(()=>{},1e6);
