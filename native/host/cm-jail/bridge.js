(req, send) => {
    "use strict";
    const AsyncFunction = (async () => {}).constructor;
    const stringify = JSON.stringify, PromiseCtor = Promise;
    const pending = Object.create(null);
    let count = 0;
    const id = req.id;
    const limit = 128;
    // Keep framing and sequence numbers outside the user realm's mutable globals.
    function callTool(tool, args = {}) {
        if (typeof tool !== "string" || count >= limit) throw Error("call rejected");
        const call_id = ++count;
        return new PromiseCtor((resolve, reject) => {
            pending[call_id] = {resolve, reject};
            send(stringify({__proto__: null, t:"call", eval_id:id, call_id, tool, args}));
        });
    }
    const cad = req.rows !== undefined;
    if (!cad) globalThis.callTool = callTool;
    (async () => {
        try {
            const val = cad ? await new AsyncFunction("rows", req.code)(req.rows) : await new AsyncFunction(req.code)();
            send(stringify({__proto__: null, t:"eval_res", id, ok:true, val:val ?? null}));
        } catch (e) {
            const kind = e instanceof InternalError && e.message === "out of memory" ? "oom" : "error";
            const err = cad ? (String(e) + "\n" + String(e?.stack ?? "").replace(/<input>:(\d+):/g, (_, n) => "script:" + Math.max(1, Number(n)-2) + ":").split("\n").slice(0, 3).join("\n")).slice(0, 1024) : kind;
            send(stringify({__proto__: null, t:"eval_res", id, ok:false, kind, err}));
        }
    })();
    return msg => {
        if (msg.t !== "call_res" || msg.eval_id !== id) return;
        const callbacks = pending[msg.call_id];
        if (!callbacks) return;
        delete pending[msg.call_id];
        if (msg.ok) callbacks.resolve(msg.val);
        else callbacks.reject(new Error(msg.err));
    };
}
