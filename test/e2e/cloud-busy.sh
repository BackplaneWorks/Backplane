#!/usr/bin/env bash
# Run against this worktree's debug build. Test a folder, a stand-in turn and
# a GitHub-style import on the active hub. Git may only use file transport.
set -euo pipefail
cd "$(dirname "$0")/../.."
. scripts/lib-bptmp.sh
bin="$PWD/native/host/target/debug/backplane-hub"
[[ -x "$bin" ]] || { echo "Build the debug hub in this worktree first" >&2; exit 1; }
root=$(mktemp -d "$BP_TMP/cloud-busy.XXXXXXXX")
trap 'rm -rf -- "$root"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$root/gitconfig" GIT_ALLOW_PROTOCOL=file
git init -q "$root/source.git"
echo fixture >"$root/source.git/README"
git -C "$root/source.git" add README
git -C "$root/source.git" -c user.name=Alex -c user.email=person@example.com commit -qm fixture
git config --file "$GIT_CONFIG_GLOBAL" "url.file://$root/source.git.insteadOf" https://github.com/example/widget.git
mkdir -p "$root/Documents/widget"
echo original >"$root/Documents/widget/README"
HUB_BIN="$bin" CASE_DIR="$root" bun - <<'JS'
import {mkdirSync, readFileSync} from 'node:fs';
import {createServer} from 'node:net';
import {once} from 'node:events';
import {client, makeStandins, startHub, stopHub, sleep} from './test/perf/lib.mjs';
import {decode} from './test/wire.mjs';

const root = process.env.CASE_DIR;
const standins = root + '/agents';
makeStandins(standins);
mkdirSync(root + '/project');
const server = createServer();
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const {port} = server.address();
await new Promise(resolve => server.close(resolve));
if (port < 3799) throw Error('Unexpected ephemeral port');
const h = await startHub({bin: process.env.HUB_BIN, home: root + '/home', standins, port,
    extraEnv: {FAKE_SECS:'3', BACKPLANE_GH:'', HOME:root, XDG_CONFIG_HOME:root + '/config', XDG_DATA_HOME:root + '/data'}});
let c;
try {
    const probe = async expected => {
        const response = await fetch(h.url + '/hello', {redirect:'error', signal:AbortSignal.timeout(5000)});
        if (!response.ok || response.headers.get('content-type') !== 'application/cbor') throw Error('Bad /hello response');
        const body = Buffer.from(await response.arrayBuffer());
        const {busy, backplane, commit} = decode(body);
        if (busy !== expected || !body.includes(Buffer.from("\x64busy" + String.fromCharCode(expected)))) {
            throw Error('Expected relay-readable busy=' + expected);
        }
        console.log('hub', backplane, commit, 'busy', busy);
    };
    await probe(0);
    c = await client(h);
    const call = async (method, params) => {
        const reply = (await c.rpc(method, params, 10000))?.o;
        if (!reply?.ok) throw Error(method + ' refused or timed out');
        return reply;
    };
    await call('project.add', {path:root + '/project'});
    const project = await c.until(5000, () => c.seen.find(e => e.$ === 'ProjectCreated')?.id);
    if (!project) throw Error('No project created');
    const {thread} = await call('thread.create', {project, title:'Idle probe', env:'local', provider:'claude'});
    await call('turn.start', {thread, text:'Exercise the idle probe'});
    for (const [state, count] of [['running', 1], ['completed', 0]]) {
        if (!await c.until(30000, () => c.seen.some(e => e.$ === 'TurnChanged' && e.thread === thread && e.state === state))) {
            throw Error('Missing turn state ' + state);
        }
        await probe(count);
    }
    // One clone.start RPC with only the repository selects a safe hub-side
    // destination. The existing folder must survive and the new thread must
    // belong to the imported project, not the linked folder.
    let job = (await call('clone.start', {repo:'example/widget'})).result;
    for (let i = 0; i < 100 && job.state === 'running'; i++) {
        await sleep(100);
        job = (await call('clone.status', {id:job.id})).result;
    }
    if (job.state !== 'done' || !job.project || job.project === project || !job.thread ||
        job.dest !== root + '/Documents/widget-2' ||
        readFileSync(root + '/Documents/widget/README', 'utf8') !== 'original\n' ||
        readFileSync(job.dest + '/README', 'utf8') !== 'fixture\n' ||
        !c.seen.some(e => e.$ === 'ThreadCreated' && e.id === job.thread && e.project === job.project)) {
        throw Error('Hub import failed at ' + job.state);
    }
    console.log('Local folder and one-call repository import passed');
} finally {
    c?.ws.close();
    stopHub(h);
    await Promise.race([once(h.proc, 'exit'), sleep(5000)]);
}
JS
