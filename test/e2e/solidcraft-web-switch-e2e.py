#!/usr/bin/env python3
"""Turning the SolidCraft Web frame to another file: warm in the running engine, a new frame when it must be, and saves to the right file.

Drives the real web bundle in headless Chrome with the hub's own bp-boot.js (read out of web.rs), against a small stand-in for the hub.
  SOLIDCRAFT_WEB_DIR=<unpacked solidcraft-web bundle> SOLIDCRAFT_BIN_DIR=<bin of the desktop runtime> python3 test/e2e/solidcraft-web-switch-e2e.py
Needs python playwright; CHROME names the browser (default google-chrome). Prints each open's time.
"""
import glob,http.server,json,os,shutil,subprocess,tempfile,threading,time
from pathlib import Path
from urllib.parse import urlparse,parse_qs
from playwright.sync_api import sync_playwright
W=os.environ['SOLIDCRAFT_WEB_DIR']; CLI=os.path.join(os.environ['SOLIDCRAFT_BIN_DIR'],'solidcraft-cli')
R=str(Path(__file__).resolve().parents[2])+'/'
tmp=tempfile.TemporaryDirectory(prefix='bp-scweb-'); D=tmp.name
os.mkdir(D+'/lk')
shutil.copy(R+'test/files/fixtures/mesh/bracket.step',D+'/part.step')
for name,src in(('lk/part','bracket'),('part','bracket'),('other','cylinder_r3')):
  subprocess.run([CLI,'run','--in',f'{R}test/files/fixtures/mesh/{src}.step','--save',f'{D}/{name}.sc','--quiet'],check=True,env={**os.environ,'XDG_DATA_HOME':D+'/xdg'})
src=open(R+'native/host/src/solidcraft/web.rs').read()
i=src.index('pub fn render_boot_js'); t=src[i:]; t=t[t.index('r#"')+3:]; t=t[:t.index('"#\n')]
js=os.path.basename(glob.glob(W+'/solidcraft-web-*.js')[0]); css=os.path.basename(glob.glob(W+'/loading-*.css')[0]); wasm=js[:-3]+'_bg.wasm'
t=t.replace('{{','\0').replace('}}','\1').replace('{step_xml}',open(R+'web/src/browser-mode/step-xml.js').read()).replace('{js_json}',json.dumps('./'+js)).replace('{wasm_json}',json.dumps('./'+wasm)).replace('\0','{').replace('\1','}')
IDX=f'''<!DOCTYPE html><html><head><meta charset=utf-8><link rel=stylesheet href="./{css}"><meta name="solidcraft-compute-worker" content="./compute-worker.js"><style>html,body{{margin:0;width:100%;height:100%}}#solidcraft_canvas{{width:100%;height:100%;display:block}}</style></head><body><canvas id="solidcraft_canvas"></canvas><div id="solidcraft_loading" role="status"></div><script type="module" src="./bp-boot.js"></script></body></html>'''
saves=[]
HOST='''<!doctype html><body style="margin:0"><iframe id=f style="width:1000px;height:700px;border:0"></iframe><script>window.msgs=[];addEventListener("message",e=>msgs.push({at:performance.now(),...e.data}))</script>'''
class H(http.server.BaseHTTPRequestHandler):
  protocol_version='HTTP/1.1'
  def log_message(s,*a):pass
  def out(s,b,ct,c=200,x={}):
    s.send_response(c);s.send_header('Content-Type',ct);s.send_header('Content-Length',str(len(b)))
    for k,v in x.items(): s.send_header(k,v)
    s.end_headers();s.wfile.write(b)
  def do_GET(s):
    u=urlparse(s.path);q=parse_qs(u.query)
    if u.path=='/': return s.out(HOST.encode(),'text/html')
    if u.path=='/files/get':
      p=os.path.join(D,q['path'][0]); return s.out(open(p,'rb').read(),'application/octet-stream') if os.path.exists(p) else s.out(b'no','text/plain',404)
    n=u.path.replace('/solidcraft-web/','',1)
    if n=='': return s.out(IDX.encode(),'text/html')
    if n=='bp-boot.js': return s.out(t.encode(),'text/javascript')
    p=os.path.join(W,n)
    if not os.path.isfile(p): return s.out(b'','text/plain',404)
    ct={'js':'text/javascript','css':'text/css','wasm':'application/wasm','svg':'image/svg+xml'}.get(n.split('.')[-1],'application/octet-stream')
    s.out(open(p,'rb').read(),ct)
  def do_POST(s):
    q=parse_qs(urlparse(s.path).query);b=s.rfile.read(int(s.headers['Content-Length']));saves.append((q['path'][0],b));s.out(json.dumps(dict(ok=True,path=q['path'][0],size=len(b))).encode(),'application/json')
srv=http.server.ThreadingHTTPServer(('127.0.0.1',0),H);threading.Thread(target=srv.serve_forever,daemon=True).start()
B=f'http://127.0.0.1:{srv.server_port}'
with sync_playwright() as pw:
  b=pw.chromium.launch(executable_path=shutil.which(os.environ.get('CHROME','google-chrome')),headless=True,args=['--use-angle=swiftshader','--enable-unsafe-swiftshader'])
  g=b.new_page(viewport=dict(width=1000,height=700)); g.goto(B+'/')
  def wait(what='bp:solidcraft:ready',to=90):
    end=time.time()+to
    while time.time()<end:
      hit=[x for x in g.evaluate('window.msgs') if x['type'] in(what,'bp:solidcraft:error')]
      if hit: return hit[0]
      g.wait_for_timeout(50)
    raise SystemExit(f"timeout waiting for {what}: {g.evaluate('window.msgs')[-5:]}")
  frame=lambda:[f for f in g.frames if '/solidcraft-web/' in f.url][0]
  run=lambda c,p={}:frame().evaluate('([c,p])=>window.solidcraft.execute(c,p)',[c,p])
  def post(**m): g.evaluate("m=>{window.msgs.length=0;document.getElementById('f').contentWindow.postMessage(m,location.origin)}",m)
  def docs(): return [(d['name'],d['dirty']) for d in run('document.list')['documents']]
  def turn(path,warm,ro=False,name=None,links=[]):
    frame().evaluate('window.__same=1'); post(type='bp:solidcraft:open',thread='t',path=path,readonly=ro,links=links); m=wait()
    same=frame().evaluate('window.__same===1'); print(f"{path:14} {'warm' if same else 'new frame':10} {m.get('loadMs')} ms",flush=True)
    assert m['type'].endswith('ready') and m['path']==path,m
    assert same==warm,f'{path}: warm={same}'
    assert [d[0] for d in docs()]==[name or Path(path).stem],docs()
  def save(): post(type='bp:solidcraft:save'); return wait('bp:solidcraft:saved',30)
  g.evaluate("document.getElementById('f').src='/solidcraft-web/?thread=t&path=lk/part.sc'"); m=wait(); assert m['type'].endswith('ready'),m; print('boot',m['loadMs'],'ms')
  turn('other.sc',True)
  turn('part.sc',True)
  turn('lk/part.sc',True)                       # the same name again
  turn('part.step',True,ro=True)                # opened, not inserted into the design before it
  assert 'Read-only' in save()['error'] and not saves
  turn('other.sc',True)                         # an untouched import counts as unsaved, and is let go; the read-only state went with it
  run('parameters.add',{'name':'kept','expression':'5 mm'})
  assert save()['path']=='other.sc' and [p for p,_ in saves]==['other.sc']
  Path(D,'saved.sc').write_bytes(saves[0][1])
  out=subprocess.run([CLI,'eval',D+'/saved.sc'],capture_output=True,text=True,env={**os.environ,'XDG_DATA_HOME':D+'/xdg'})
  assert out.returncode==0 and 'kept' in out.stdout,out.stderr
  turn('part.sc',True)                          # after a save
  run('parameters.add',{'name':'lost','expression':'5 mm'})
  turn('other.sc',False)                        # never warm over an edit
  turn('part.sc',False,links=[['other.sc','other.sc']]) # linked files are staged at boot
  post(type='bp:solidcraft:open',thread='t',path='nope.sc',readonly=False,links=[]); m=wait(); assert 'not found' in m.get('error','').lower(),m
  assert len(saves)==1
  b.close()
print('ok')
