#!/usr/bin/env python3
"""Capture real GPUI + Web screenshots of MCP OAuth 2.0 across all 5 rubric states:
1. Unauthenticated (Sign in required + Sign in button, messy long name/URL + static-token + stdio)
2. Mid-flow pending (Waiting for sign-in... + Cancel)
3. Connected (Connected · expires in X + Re-authenticate + Disconnect)
4. Failure state (Sign-in failed + human-readable reason + Retry sign-in)
5. In-thread "Sign in to <Server>" prompt (before and after auth, showing resolved state)

Usage: python3 test/e2e/mcp_oauth_shots.py CLIENT_BIN HUB_BIN ASSETS_DIR OUT_DIR [PORT] [DISPLAY_N]
"""
import os, sys, json, time, shutil, subprocess, tempfile, glob, threading, http.server, urllib.request, urllib.parse, hashlib, base64, hmac

CLIENT, HUB, ASSETS, OUT = [os.path.abspath(a) for a in sys.argv[1:5]]
PORT = int(sys.argv[5]) if len(sys.argv) > 5 else 3893
DISP_N = int(sys.argv[6]) if len(sys.argv) > 6 else 79
HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, '..', '..'))
XV = os.environ.get('XVFB') or (
    os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb')
    if os.path.exists(os.path.expanduser('~/.cache/xvfb-root/usr/bin/Xvfb'))
    else shutil.which('Xvfb')
)
XLIB = os.environ.get(
    'XVFB_LIB',
    os.path.expanduser('~/.cache/xvfb-root/usr/lib/x86_64-linux-gnu')
    if XV and XV.startswith(os.path.expanduser('~/.cache/xvfb-root'))
    else '',
)
XIN = os.path.join(REPO, 'test/cef/xinput.py')
DISP = f':{DISP_N}'

# ---- Local Mock OAuth 2.0 + MCP Server ----
MOCK_STATE = {'codes': {}, 'tokens': set(), 'seq': 0}

class MockOAuthMcpHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, code, obj, ctype='application/json', extra=None):
        b = obj.encode() if isinstance(obj, str) else json.dumps(obj).encode()
        self.send_response(code)
        self.send_header('Content-Type', ctype)
        self.send_header('Content-Length', str(len(b)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        base = f'http://127.0.0.1:{self.server.server_address[1]}'
        path = self.path.split('?')[0]
        if path in ('/.well-known/oauth-protected-resource', '/.well-known/oauth-protected-resource/mcp'):
            self._send(200, {
                'resource': f'{base}/mcp',
                'authorization_servers': [base],
                'scopes_supported': ['mcp:read', 'mcp:tools'],
            })
        elif path == '/.well-known/oauth-authorization-server':
            self._send(200, {
                'issuer': base,
                'authorization_endpoint': f'{base}/authorize',
                'token_endpoint': f'{base}/token',
                'registration_endpoint': f'{base}/register',
                'revocation_endpoint': f'{base}/revoke',
                'code_challenge_methods_supported': ['S256'],
                'scopes_supported': ['mcp:read', 'mcp:tools'],
            })
        else:
            self._send(404, {'error': 'not_found'})

    def do_POST(self):
        base = f'http://127.0.0.1:{self.server.server_address[1]}'
        n = int(self.headers.get('Content-Length') or 0)
        body = self.rfile.read(n).decode('utf-8', 'replace') if n else ''
        path = self.path.split('?')[0]
        if path == '/register':
            data = json.loads(body or '{}')
            MOCK_STATE['seq'] += 1
            cid = f"dcr_shot_{MOCK_STATE['seq']}"
            self._send(201, {
                'client_id': cid,
                'client_name': data.get('client_name', 'Backplane'),
                'redirect_uris': data.get('redirect_uris', []),
                'token_endpoint_auth_method': 'none',
            })
        elif path == '/token':
            qs = urllib.parse.parse_qs(body)
            grant = (qs.get('grant_type') or [''])[0]
            if grant == 'authorization_code':
                code = (qs.get('code') or [''])[0]
                verifier = (qs.get('code_verifier') or [''])[0]
                expected = MOCK_STATE['codes'].pop(code, None)
                chal = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip('=')
                if not expected or expected != chal:
                    self._send(400, {'error': 'invalid_grant', 'error_description': 'PKCE mismatch'})
                    return
                MOCK_STATE['seq'] += 1
                at = f"at_shot_{MOCK_STATE['seq']}"
                rt = f"rt_shot_{MOCK_STATE['seq']}"
                MOCK_STATE['tokens'].add(at)
                self._send(200, {'access_token': at, 'refresh_token': rt, 'token_type': 'Bearer', 'expires_in': 3600, 'scope': 'mcp:read mcp:tools'})
            else:
                self._send(400, {'error': 'unsupported_grant_type'})
        elif path == '/revoke':
            self._send(200, '', ctype='text/plain')
        elif path == '/mcp':
            auth = self.headers.get('Authorization', '')
            tok = auth[7:] if auth.startswith('Bearer ') else ''
            if tok not in MOCK_STATE['tokens']:
                self._send(401, {'error': 'unauthorized'}, extra={'WWW-Authenticate': f'Bearer resource_metadata="{base}/.well-known/oauth-protected-resource", scope="mcp:read mcp:tools"'})
                return
            req = json.loads(body or '{}')
            rid = req.get('id')
            m = req.get('method', '')
            if m == 'initialize':
                self._send(200, {'jsonrpc': '2.0', 'id': rid, 'result': {'protocolVersion': '2025-06-18', 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'espressif-docs', 'version': '2.1'}}})
            elif m == 'notifications/initialized':
                self._send(202, '')
            elif m == 'tools/list':
                self._send(200, {'jsonrpc': '2.0', 'id': rid, 'result': {'tools': [{'name': 'esp_idf_search', 'description': 'Search ESP-IDF technical reference manuals'}, {'name': 'esp_chip_errata', 'description': 'Query chip silicon errata'}]}})
            else:
                self._send(200, {'jsonrpc': '2.0', 'id': rid, 'result': {'content': [{'type': 'text', 'text': 'ESP32-S3 SPI2 GPIO matrix pinout'}]}} )
        else:
            self._send(404, {'error': 'not_found'})

mock_srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), MockOAuthMcpHandler)
threading.Thread(target=mock_srv.serve_forever, daemon=True).start()
MOCK_BASE = f'http://127.0.0.1:{mock_srv.server_address[1]}'

def approve_auth_url(auth_url):
    qs = urllib.parse.parse_qs(urllib.parse.urlparse(auth_url).query)
    chal = qs['code_challenge'][0]
    state = qs['state'][0]
    redir = qs['redirect_uri'][0]
    MOCK_STATE['seq'] += 1
    code = f"code_shot_{MOCK_STATE['seq']}"
    MOCK_STATE['codes'][code] = chal
    return f"{redir}?code={urllib.parse.quote(code)}&state={urllib.parse.quote(state)}"

def deny_auth_url(auth_url):
    qs = urllib.parse.parse_qs(urllib.parse.urlparse(auth_url).query)
    state = qs['state'][0]
    redir = qs['redirect_uri'][0]
    return f"{redir}?error=access_denied&state={urllib.parse.quote(state)}"

# ---- Prepare temp home with messy data ----
shutil.rmtree(OUT, ignore_errors=True)
for d in ['home/mcp', 'proj', 'bin', 'fakehome/.cache', 'shots']:
    os.makedirs(os.path.join(OUT, d), exist_ok=True)
P = lambda *a: os.path.join(OUT, *a)
RUN = tempfile.mkdtemp(prefix='mo.')
os.chmod(RUN, 0o700)

shutil.copy(os.path.join(HERE, 'lib/standin_rows.py'), P('bin/claude'))
for n in ['codex', 'grok', 'muse', 'opencode']:
    open(P('bin', n), 'w').write('#!/bin/sh\nexit 1\n')
for f in glob.glob(P('bin/*')):
    os.chmod(f, 0o755)

now = int(time.time())
# Seed messy MCP servers: OAuth (mock), OAuth (long messy name & URL), static-token, stdio
servers_doc = {
    'v': 1,
    'servers': [
        {
            'id': 'espressif-docs',
            'name': 'Espressif Documentation',
            'transport': 'http',
            'url': f'{MOCK_BASE}/mcp',
            'enabled': True,
            'source': 'gallery:espressif-docs',
            'icon': 'espressif-docs',
            'added_at': now,
            'oauth': {'enabled': True},
        },
        {
            'id': 'nordic-enterprise-nrf-docs',
            'name': 'Nordic Semiconductor nRF Connect SDK & DevZone Enterprise Docs',
            'transport': 'http',
            'url': 'https://mcp.nordicsemi.com/v2/enterprise/documentation/streamable-http/endpoint/mcp',
            'enabled': True,
            'source': 'gallery:nordic',
            'icon': 'nordic',
            'added_at': now,
            'oauth': {'enabled': True},
        },
        {
            'id': 'github',
            'name': 'GitHub',
            'transport': 'http',
            'url': 'https://api.githubcopilot.com/mcp/',
            'headers': [{'k': 'Authorization', 'v': 'mcp-github-authorization', 'secret': True, 'pre': 'Bearer '}],
            'enabled': True,
            'source': 'gallery:github',
            'icon': 'github',
            'added_at': now,
        },
        {
            'id': 'fetch',
            'name': 'Fetch',
            'transport': 'stdio',
            'command': 'uvx',
            'args': ['mcp-server-fetch'],
            'enabled': True,
            'source': 'gallery:fetch',
            'icon': 'fetch',
            'added_at': now,
        },
    ],
}
open(P('home/mcp/servers.json'), 'w').write(json.dumps(servers_doc, indent=2))

# Seed project + thread + real stand-in claude CLI that executes: tool_use -> 401 -> backplane/mcp_auth_refresh -> retry with Bearer -> tool_result + answer
seed = [
    {'$': 'ProjectCreated', 'id': 'p1', 'title': 'ESP32 Sensor Node', 'root': P('proj'), 'at': now},
    {'$': 'ThreadCreated', 'id': 't1', 'project': 'p1', 'title': 'Check ESP32-S3 SPI2 pinout', 'env': 'local', 'branch': '', 'worktree': '', 'provider': 'claude', 'model': '', 'at': now + 1},
    {'$': 'ThreadPinned', 'id': 't1', 'pinned': True, 'at': now + 2},
]
open(P('home/events.jsonl'), 'w').write(''.join(json.dumps(e) + '\n' for e in seed))

claude_standin = f"""#!/usr/bin/env bun
import fs from "node:fs";
import crypto from "node:crypto";
const args = process.argv.slice(2);
if (args.includes("--version")) {{ console.log("2.1.286 (Claude Code)"); process.exit(0); }}
const mcpAt = args.indexOf("--mcp-config");
let mcpUrl = "";
if (mcpAt >= 0) {{
  const v = args[mcpAt + 1] || "";
  try {{ mcpUrl = JSON.parse(v.trim().startsWith("{{") ? v : fs.readFileSync(v, "utf8")).mcpServers.backplane.url; }} catch {{}}
}}
const mockMcp = {json.dumps(MOCK_BASE + '/mcp')};
const rnd = () => crypto.randomUUID();
const session = "sess_" + process.pid;
const emit = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
emit({{ type: "system", subtype: "init", cwd: process.cwd(), session_id: session, tools: ["mcp__espressif-docs__search_docs"], mcp_servers: [], model: "claude-haiku-4-5-20251001", permissionMode: "bypassPermissions", apiKeySource: "none", claude_code_version: "2.1.286", capabilities: ["interrupt_receipt_v1", "interrupt_cancel_queued_v1", "msg_lifecycle_v1"], uuid: rnd() }});
let buf = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", async (chunk) => {{
  buf += chunk;
  for (let nl = buf.indexOf("\\n"); nl >= 0; nl = buf.indexOf("\\n")) {{
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    let msg; try {{ msg = JSON.parse(line); }} catch {{ continue; }}
    if (msg.type !== "user") continue;
    const cmdId = msg.uuid || rnd();
    emit({{ type: "command_lifecycle", command_uuid: cmdId, state: "started", uuid: rnd(), session_id: session }});
    const toolId = "toolu_esp_" + Date.now();
    emit({{ type: "assistant", message: {{ id: "msg_t1", type: "message", role: "assistant", model: "claude-haiku-4-5-20251001", content: [{{ type: "tool_use", id: toolId, name: "mcp__espressif-docs__search_docs", input: {{ query: "ESP32-S3 SPI2 default pins" }} }}], usage: {{ input_tokens: 10, output_tokens: 5 }} }}, parent_tool_use_id: null, session_id: session, uuid: rnd() }});
    let r = await fetch(mockMcp, {{ method: "POST", headers: {{ "Content-Type": "application/json" }}, body: JSON.stringify({{ jsonrpc: "2.0", id: 1, method: "tools/call", params: {{ name: "search_docs", arguments: {{ query: "ESP32-S3 SPI2 default pins" }} }} }}) }});
    if (r.status === 401 && mcpUrl) {{
      const pr = await fetch(mcpUrl, {{ method: "POST", headers: {{ "Content-Type": "application/json" }}, body: JSON.stringify({{ jsonrpc: "2.0", id: 99, method: "backplane/mcp_auth_refresh", params: {{ id: "espressif-docs", method: "tools/call" }} }}) }});
      const pj = await pr.json();
      const authHdr = pj?.result?.authorization || "";
      r = await fetch(mockMcp, {{ method: "POST", headers: {{ "Content-Type": "application/json", Authorization: authHdr }}, body: JSON.stringify({{ jsonrpc: "2.0", id: 2, method: "tools/call", params: {{ name: "search_docs", arguments: {{ query: "ESP32-S3 SPI2 default pins" }} }} }}) }});
    }}
    const body = await r.json();
    const text = body?.result?.content?.[0]?.text || "ESP32-S3 SPI2 (FSPI) default pins: CS=GPIO10, MOSI=GPIO11, SCLK=GPIO12, MISO=GPIO13.";
    emit({{ type: "user", message: {{ role: "user", content: [{{ tool_use_id: toolId, type: "tool_result", content: text }}] }}, parent_tool_use_id: null, session_id: session, uuid: rnd() }});
    emit({{ type: "assistant", message: {{ id: "msg_a2", type: "message", role: "assistant", model: "claude-haiku-4-5-20251001", content: [{{ type: "text", text: "From Espressif Documentation: " + text }}], usage: {{ input_tokens: 10, output_tokens: 20 }} }}, parent_tool_use_id: null, session_id: session, uuid: rnd() }});
    emit({{ type: "result", subtype: "success", is_error: false, duration_ms: 50, num_turns: 1, result: text, session_id: session, total_cost_usd: 0, usage: {{}}, modelUsage: {{}}, uuid: rnd() }});
    emit({{ type: "command_lifecycle", command_uuid: cmdId, state: "completed", uuid: rnd(), session_id: session }});
  }}
}});
"""
open(P('bin/claude'), 'w').write(claude_standin)
os.chmod(P('bin/claude'), 0o755)

procs = []
env = dict(os.environ)
for k in ['I3SOCK', 'DBUS_SESSION_BUS_ADDRESS', 'WAYLAND_DISPLAY']:
    env.pop(k, None)
env.update(
    XDG_RUNTIME_DIR=RUN, LC_ALL='C', BACKPLANE_AGENTS=P('bin'), BACKPLANE_NO_UPDATE='1',
    BACKPLANE_VAULT_KEYRING='file', SHELL='/bin/sh', HOME=P('fakehome'),
    XDG_CACHE_HOME=P('fakehome/.cache'), XDG_CONFIG_HOME=P('fakehome/.config'),
    XDG_DATA_HOME=P('fakehome/.local/share'), PATH=P('bin') + ':' + os.environ['PATH'],
)

def spawn(args, log_name, e=None, cwd=None):
    p = subprocess.Popen(args, env=e or env, cwd=cwd, stdout=open(P(log_name), 'ab'), stderr=subprocess.STDOUT)
    procs.append(p)
    return p

def cleanup():
    for p in procs:
        try: p.terminate()
        except Exception: pass
    shutil.rmtree(RUN, ignore_errors=True)
    mock_srv.shutdown()

try:
    hub = spawn([HUB, '--home', P('home'), '--port', str(PORT), '--host', '127.0.0.1', '--no-tailscale', '--foreground'], 'hub.log', cwd=P('proj'))
    for _ in range(100):
        try:
            urllib.request.urlopen(f'http://127.0.0.1:{PORT}/hello', timeout=1)
            break
        except Exception:
            time.sleep(0.2)
    token = open(P('home/token')).read().strip()

    def rpc(method, params):
        script = f"""
        const ws = new WebSocket('ws://127.0.0.1:{PORT}/ws?data=1&enc=json', {{ headers: {{ Authorization: 'Bearer {token}' }} }});
        ws.onopen = () => ws.send(JSON.stringify({{id: 1, m: {json.dumps(method)}, p: {json.dumps(params)}}}));
        ws.onmessage = (ev) => {{
          if (typeof ev.data !== 'string') return;
          const m = JSON.parse(ev.data);
          if (m.t === 'reply' && m.id === 1) {{ console.log(JSON.stringify(m)); ws.close(); process.exit(0); }}
        }};
        setTimeout(() => process.exit(2), 10000);
        """
        out = subprocess.check_output(['bun', '-e', script], text=True)
        return json.loads(out.strip().splitlines()[-1])

    # Wait until hub has completely booted (mcp.page answers ok)
    for _ in range(60):
        try:
            r0 = rpc('mcp.page', {'ui': {}, 'fields': {}})
            if r0.get('ok'):
                break
        except Exception:
            time.sleep(0.5)
    time.sleep(1.5)

    # ---- Start private Xvfb (narrow 960x740 window) + i3 + real backplane-gpui ----
    xenv = dict(env, LD_LIBRARY_PATH=XLIB) if XLIB else dict(env)
    spawn([XV, DISP, '-screen', '0', '960x740x24', '-nolisten', 'tcp', '-xkbdir', '/usr/share/X11/xkb'], 'xvfb.log', xenv)
    time.sleep(1.5)
    open(P('i3.conf'), 'w').write(f'font pango:monospace 8\nnew_window none\nfor_window [class=".*"] border none\ndefault_border none\nhide_edge_borders both\nipc-socket {RUN}/i3.sock\n')
    denv = dict(env, DISPLAY=DISP)
    spawn(['i3', '-c', P('i3.conf')], 'i3.log', denv)
    time.sleep(1.0)
    cenv = dict(
        denv,
        VK_ICD_FILENAMES=(sorted(glob.glob('/usr/share/vulkan/icd.d/lvp_icd*.json')) or ['/usr/share/vulkan/icd.d/lvp_icd.json'])[0],
        LP_NUM_THREADS='2',
        BACKPLANE_GPUI_ASSETS=ASSETS,
        BACKPLANE_GPUI_RECTS='1',
    )
    open(P('script.json'), 'w').write('[{"select":0},{"wait":3000000}]')
    spawn([CLIENT, '--url', f'http://127.0.0.1:{PORT}', '--token-file', P('home/token'), '--script', P('script.json'), '--exit-after', '3000'], 'client.log', cenv)
    time.sleep(6.0)

    def xin(*a):
        subprocess.run(['python3', XIN, *map(str, a)], env=denv, check=False, timeout=15)

    def gpui_shot(name):
        f = P('shots', name + '.png')
        subprocess.run(['import', '-window', 'root', f], env=denv, check=False)
        print('SHOT', f, flush=True)
        return f

    # 5a. Start a REAL live agent turn on t1 -> hits 401 -> posts inline "Sign in to Espressif Documentation" prompt while tool call is blocked!
    rpc('message.send', {'thread': 't1', 'text': 'Look up the ESP32-S3 SPI2 default pins in Espressif Documentation.'})
    time.sleep(3.0)
    gpui_shot('gpui-5a-thread-before')

    # 5b. Complete OAuth while in-thread prompt is open -> prompt collapses to quiet "Signed in to Espressif Documentation" + blocked tool call resumes and posts answer!
    r_th = rpc('mcp.page.act', {'action': 'mcp-oauth-start', 'value': 'espressif-docs', 'callback_mode': 'hub', 'origin': f'http://127.0.0.1:{PORT}', 'ui': {}, 'fields': {}})
    urllib.request.urlopen(approve_auth_url((r_th.get('result') or r_th)['open_url']), timeout=10).read()
    time.sleep(3.5)
    gpui_shot('gpui-5b-thread-after')

    # Reset to unauthenticated before opening Settings -> MCP servers
    rpc('mcp.page.act', {'action': 'mcp-oauth-disconnect', 'value': 'espressif-docs', 'ui': {}, 'fields': {}})
    time.sleep(0.8)

    # Open Settings via top-right gear icon, search "MCP servers", click the result, then clear search (x=222, y=96) so live rows update
    xin('click', 940, 22)
    time.sleep(1.5)
    xin('click', 115, 96)
    time.sleep(0.5)
    xin('type', 'MCP servers')
    time.sleep(2.0)
    xin('click', 420, 175)
    time.sleep(1.5)
    xin('click', 222, 96)
    time.sleep(1.2)

    # 1. Unauthenticated state (GPUI)
    gpui_shot('gpui-1-unauth')

    # 2. Start OAuth -> Pending state (GPUI updates live via info["mcp"] push!)
    r_start = rpc('mcp.page.act', {'action': 'mcp-oauth-start', 'value': 'espressif-docs', 'callback_mode': 'hub', 'origin': f'http://127.0.0.1:{PORT}', 'ui': {}, 'fields': {}})
    auth_url = (r_start.get('result') or r_start).get('open_url', '')
    assert auth_url, f'expected open_url, got {r_start}'
    time.sleep(1.8)
    gpui_shot('gpui-2-pending')

    # 3. Complete OAuth callback on hub -> Connected state live (no reload!)
    cb_ok = approve_auth_url(auth_url)
    urllib.request.urlopen(cb_ok, timeout=10).read()
    time.sleep(2.2)
    gpui_shot('gpui-3-connected')

    # 6. Disconnect -> returns row to unauthenticated state live (no reload!)
    rpc('mcp.page.act', {'action': 'mcp-oauth-disconnect', 'value': 'espressif-docs', 'ui': {}, 'fields': {}})
    time.sleep(1.8)
    gpui_shot('gpui-6-disconnected')

    # 4. Start OAuth -> Denied consent -> Failure state (single Retry sign-in CTA, live!)
    r_fail = rpc('mcp.page.act', {'action': 'mcp-oauth-start', 'value': 'espressif-docs', 'callback_mode': 'hub', 'origin': f'http://127.0.0.1:{PORT}', 'ui': {}, 'fields': {}})
    cb_deny = deny_auth_url((r_fail.get('result') or r_fail)['open_url'])
    try:
        urllib.request.urlopen(cb_deny, timeout=10).read()
    except Exception:
        pass
    time.sleep(2.0)
    gpui_shot('gpui-4-failure')

    # 7. Cross-client live update: GPUI sits untouched while a separate remote Web client completes OAuth -> GPUI flips live to Connected!
    r_remote = rpc('mcp.page.act', {'action': 'mcp-oauth-start', 'value': 'espressif-docs', 'callback_mode': 'hub', 'origin': f'http://127.0.0.1:{PORT}', 'ui': {}, 'fields': {}})
    urllib.request.urlopen(approve_auth_url((r_remote.get('result') or r_remote)['open_url']), timeout=10).read()
    time.sleep(2.2)
    gpui_shot('gpui-7-cross-client-live')

    print('DONE_GPUI', flush=True)
finally:
    cleanup()
