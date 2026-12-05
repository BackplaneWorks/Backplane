// bun test/e2e/ios/skill-hub.mjs HUB_BIN OUT PORT: a private hub on a temp home for the iOS skill pills (UITests/SkillPillTests.swift, skill-pills.sh): a
// project whose folder has the skill `pdf-tools` (.claude/skills, which the thread's Claude loads itself), the skill `house-notes` in its .agents/skills
// (Claude is told to read its file) and a thread (t5) whose message names both and `$made-up-skill`, which is no skill. Writes OUT/state.json
// {url, token, pid} and stays up (f-ctl.mjs beside it, as for copy-hub.mjs). Stand-in agents only (lib/standin_rows.py); HOME is the temp home.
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
const seed=[{$:'ProjectCreated',id:'p1',title:'pills',root:OUT+'/proj',at:now},
  {$:'ThreadCreated',id:'t5',project:'p1',title:'Skill pills',env:'local',branch:'',worktree:'',provider:'claude',model:'',at:now+1},
  {$:'MessagePosted',thread:'t5',msg:'sp0',role:'user',text:'$pdf-tools first, then $made-up-skill and $house-notes for the notes. $HOME stays as it is, and $pdf-tools again.',at:now+1},
  {$:'MessagePosted',thread:'t5',msg:'sp1',role:'assistant',text:'Done.',at:now+2},
  {$:'SettingSet',key:'onboard.done',value:'1',at:now+3}];
writeFileSync(OUT+'/home/events.jsonl',seed.map(e=>JSON.stringify(e)+'\n').join(''));
const env={...process.env,BACKPLANE_AGENTS:OUT+'/bin',PATH:`${OUT}/bin:${process.env.PATH}`,BACKPLANE_NO_UPDATE:'1',SHELL:'/bin/bash',FAKE_LOG:OUT+'/fake.log',FAKE_SECS:'600',HOME:OUT+'/home'};
delete env.DISPLAY;delete env.WAYLAND_DISPLAY;delete env.CODEX_HOME;
const out=openSync(OUT+'/hub.log','a');const hub=spawn(BIN,['--home',OUT+'/home','--port',PORT,'--host','127.0.0.1','--no-tailscale','--foreground'],{env,stdio:['ignore',out,out],cwd:OUT+'/proj'});
for(let i=0;i<300;i++){try{if((await fetch(`http://127.0.0.1:${PORT}/hello`)).status===200)break}catch{}await sleep(100)}
const token=readFileSync(OUT+'/home/token','utf8').trim();
writeFileSync(OUT+'/state.json',JSON.stringify({url:`http://127.0.0.1:${PORT}`,token,pid:hub.pid}));console.log(JSON.stringify({url:`http://127.0.0.1:${PORT}`,pid:hub.pid}));
process.on('SIGTERM',()=>{hub.kill();process.exit(0)});setInterval(()=>{},1e6);
