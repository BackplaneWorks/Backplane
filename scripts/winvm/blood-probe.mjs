// Send selection through the real hub. The desktop test checks the resulting
// editor selection and camera independently over its existing named pipe.
import assert from "node:assert/strict";
import { encode, decode } from "../../test/wire.mjs";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

const [port, token, root, child, pin, filePin] = process.argv.slice(2);
const auth = readFileSync(token, "utf8").trim();
const ws = new WebSocket(`ws://127.0.0.1:${port}/ws?view=1&mobile=1&enc=cbor`,
    {headers: {Authorization: "Bearer " + auth}});
ws.binaryType = "arraybuffer";
const timeout = setTimeout(() => { console.log("Hub probe timed out"); process.exit(1); }, child === "--studio" ? 310000 : 60000);
await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = () => reject(Error("Could not connect to test hub"));
});
let id = 0;
function rpc(method, params) {
    return new Promise((resolve, reject) => {
        const request = ++id;
        ws.onmessage = ({data}) => {
            const reply = decode(data);
            if (reply.t !== "reply" || reply.id !== request) return;
            if (!reply.ok) reject(Error(method + " " + JSON.stringify(reply.error ?? reply.err)));
            else resolve(reply.result ?? reply);
        };
        ws.onclose = () => reject(Error("Disconnected during " + method));
        ws.send(encode({id: request, m: method, p: params}));
    });
}

if (child === "--studio") {
    try {
        const result = await rpc("sexcrandr.pane", {thread: "t1", action: "scene"});
        assert.equal(result.phase, "scene");
        assert.ok(result.scene);
        console.log("Studio scene verified");
    } catch (error) {
        console.log(String(error.message).slice(-520));
        process.exitCode = 1;
    }
    clearTimeout(timeout);
    ws.close();
} else {
    const {items} = await rpc("kicad.blood.scene", {root, path: join(root, child)});
    const [ref, number] = (filePin || pin).split(".");
    const matches = items.filter(i => i.kind === 21 && i.name === number && items[i.parent]?.ref === ref);
    assert.equal(matches.length, 1, "Expected exactly one fixture pin");
    const [item] = matches;
    const boards = readdirSync(root).filter(name => name.endsWith(".kicad_pcb"));
    assert.equal(boards.length, 1);
    const result = await rpc("editor.kicad.select", {
        project: join(root, boards[0].replace(/\.kicad_pcb$/, ".kicad_sch")), pins: [pin], zoom: true, show: "SCH", from: "viewer",
    });
    assert.equal(result.via, "blood");
    assert.deepEqual(result.found.pins, [pin]);
    console.log(JSON.stringify({
        pin, number, parent: items[item.parent].uuid,
        x: (item.x0 + item.x1) / 2e6, y: (item.y0 + item.y1) / 2e6,
    }));
    clearTimeout(timeout);
    ws.close();
}
