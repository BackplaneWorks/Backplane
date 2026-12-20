// Local, isolated hub with a holding stand-in. Never call a model or pass
// through accounts. Each invocation requires a new disposable directory.
import {startHub, stopHub, client, sleep} from "../../../test/perf/lib.mjs";
import {mkdirSync, writeFileSync, cpSync, existsSync} from "node:fs";
import {resolve} from "node:path";

const [bin, rt, work, portArg] = process.argv.slice(2);
const port = Number(portArg);
if (!bin || !rt || !work || resolve(work)!==work || !Number.isInteger(port) || port<3799) throw Error("usage: bun fixture.mjs HUB RUNTIME NEW_ABS_DIR PORT");
mkdirSync(work,{mode:0o700});
for(const d of ["user","bin","run","config","cache","project"]) mkdirSync(work+"/"+d,{mode:0o700});
for(const arm of ["baseline","candidate"]) {
  for(const demo of ["stickhub","ecc83"]) {
    cpSync(rt+"/share/kicad/demos/"+demo,work+"/project/"+arm+"/"+demo,{recursive:true, filter:src=>! /ecc83-pp\.kicad_(sch|pcb|pro)$/.test(src)});
  }
}
writeFileSync(work+"/bin/claude", `#!/usr/bin/env python3
import json,sys,time,pathlib
if "--mcp-config" not in sys.argv: sys.exit(1)
config=sys.argv[sys.argv.index("--mcp-config")+1]
if not config.lstrip().startswith("{"): config=pathlib.Path(config).read_text()
sys.stdin.readline()
print(json.dumps({"type":"system","subtype":"init","session_id":"bench"}),flush=True)
pathlib.Path(${JSON.stringify(work+"/url")}).write_text(json.loads(config)["mcpServers"]["backplane"]["url"])
while not pathlib.Path(${JSON.stringify(work+"/stop")}).exists(): time.sleep(.2)
`,{mode:0o700});
for(const k of Object.keys(process.env)) if(/^(BACKPLANE_|CLAUDE|OPENAI|ANTHROPIC|CODEX|DISPLAY|WAYLAND)/.test(k)) delete process.env[k];
process.env.PATH=process.env.PATH.split(":").filter(p=>!p.endsWith("/shims")).join(":");
const hub=await startHub({bin,home:work+"/home",port,host:"127.0.0.1",standins:work+"/bin",unsetEnv:["DISPLAY","WAYLAND_DISPLAY","DBUS_SESSION_BUS_ADDRESS","XDG_RUNTIME_DIR"],log:work+"/hub.log",cap:"6G",
  extraEnv:{HOME:work+"/user",XDG_CONFIG_HOME:work+"/config",XDG_DATA_HOME:work+"/user/data",XDG_CACHE_HOME:work+"/cache",
    KICAD_CONFIG_HOME:work+"/config/kicad",BACKPLANE_KICAD_CLI:rt+"/bin/kicad-cli",BACKPLANE_NO_UPDATE:"1"}});
try {
  const c=await client(hub,{});
  const project=work+"/project";
  c.send("project.add",{path:project});
  const pc=await c.until(15000,()=>c.seen.find(x=>x.$==="ProjectCreated"&&x.root===project));
  if(!pc) throw Error("project.add failed");
  c.send("thread.create",{project:pc.id,title:"KiCad IPC benchmark",provider:"claude",env:"local"});
  const th=await c.until(15000,()=>c.seen.find(x=>x.$==="ThreadCreated"&&x.project===pc.id&&x.title==="KiCad IPC benchmark"));
  if(!th) throw Error("thread.create failed");
  const start=await c.rpc("turn.start",{thread:th.id,text:"Hold for KiCad benchmark"});
  if (!start?.o?.ok) throw Error(start?.o?.error || "turn failed");
  if(!await c.until(30000,()=>existsSync(work+"/url"))) throw Error("stand-in failed");
  writeFileSync(work+"/fixture.json",JSON.stringify({port,rt:resolve(rt),work}));
  console.log("ready");
  while(!existsSync(work+"/stop")) await sleep(300);
  c.ws.close();
} finally {stopHub(hub);}
