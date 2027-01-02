# A WebSocket relay for the history checks (history-rig.sh): listen on 127.0.0.1 LPORT, forward to 127.0.0.1 RPORT. It counts a phone's
# older-page requests (`thread.entries` with `before`) and, as a file DIR/mode says, holds each back ("hold", or "hold:<thread>" for one thread's; the phone's later requests wait behind it, until the mode is another; "open:<thread>" does so with the request that opens it) or has the hub refuse it
# ("fail": the method's name is changed on the way). "tail" lets it through
# and has 40 new messages reach the phone at the end of that thread together with the page. "cut" closes every connection and takes none. DIR/pages gets a line per request: thread, cursor. LPORT+1 answers GET /mode/<mode>, /pages, /reply/<method>/<thread>/<result> and /clear.
# GET /play?<json, percent-encoded> sends [[ms, frame], ...] to every phone as the hub's own frames, each `ms` after the one before it: a turn that runs and ends.
# usage: history-relay.py LPORT RPORT DIR
import asyncio, json, os, re, sys, urllib.parse
lp, rp, d = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
live = set()
phones = set()   # the sockets of phones past their handshake
playing = set()
net = {"kbps": 0, "ms": 0}   # a slow line to the phone (GET /net/<kbps>/<ms>): every byte of the hub's takes its time on it, and then the delay. 0: as it is
free = {}   # when a phone's line is free again
asked = {}   # the older-page requests on their way: request id, thread
secret_reads = {}   # secret.asks requests per thread, never values
room_reads = {}   # completed room.posts replies, per room
set_asked = {}   # requests on their way that get a set answer: request id, (method, thread)
set_replies = {}   # the set answers: (method, thread), result
room_extra = {}   # synthetic post appended to room.posts replies, per room (for reconnect assertions)


def mode():
    try: return open(os.path.join(d, "mode")).read().strip()
    except OSError: return ""


def give(w, data):
    """To the phone, over the line as it is now. What was written first arrives first."""
    loop = asyncio.get_running_loop(); now = loop.time(); sent, last = free.get(w, (0, 0))
    if not net["kbps"] and last <= now: return w.write(data)
    sent = max(now, sent) + (len(data) / (net["kbps"] * 125) if net["kbps"] else 0)
    last = max(last + 1e-5, sent + net["ms"] / 1000); free[w] = (sent, last)
    loop.call_at(last, lambda: None if w.is_closing() else w.write(data))


async def pipe(r, w, slow=False):
    while data := await r.read(65536): give(w, data) if slow else w.write(data); await w.drain()


async def frame(r):
    h = await r.readexactly(2)
    n, ext = h[1] & 127, b""
    if n == 126: ext = await r.readexactly(2); n = int.from_bytes(ext, "big")
    elif n == 127: ext = await r.readexactly(8); n = int.from_bytes(ext, "big")
    mask = await r.readexactly(4) if h[1] & 128 else b""
    return h, ext, mask, await r.readexactly(n)


async def up(r, w, room_asked):
    """The phone's side: the handshake as it is, then frame by frame."""
    # no compression: a deflated reply cannot be read here, so "tail" never saw the page it goes with
    head = re.sub(rb"&z=[^& ]*|(?<=\?)z=[^& ]*&?", b"", await r.readuntil(b"\r\n\r\n"), count=1); w.write(head)
    if b"upgrade: websocket" not in head.lower(): return await pipe(r, w)
    while True:
        h, ext, mask, body = await frame(r)
        if mask and b"" != body:
            plain = bytes(b ^ mask[i & 3] for i, b in enumerate(body))
            if b'"secret.asks"' in plain:
                q = json.loads(plain)
                if q.get("m") == "secret.asks":
                    tid = q.get("p", {}).get("thread", "")
                    secret_reads[tid] = secret_reads.get(tid, 0) + 1
                    if mode() == "fail-secret-once":
                        open(os.path.join(d, "mode"), "w").close()
                        plain = plain.replace(b'"secret.asks"', b'"secret.fail"')
                        body = bytes(b ^ mask[i & 3] for i, b in enumerate(plain))
            if b'"room.posts"' in plain:
                q = json.loads(plain)
                if q.get("m") == "room.posts" and q.get("id") is not None:
                    room_asked[q["id"]] = q.get("p", {}).get("room", "")
            if b'"room.post"' in plain:   # "hold-post" keeps a room post from the hub, "fail-post" has it refused
                while mode() == "hold-post": await asyncio.sleep(0.05)
                if mode() == "fail-post":
                    plain = plain.replace(b'"room.post"', b'"room.pozt"')
                    body = bytes(b ^ mask[i & 3] for i, b in enumerate(plain))
            if any(m.encode() in plain for m, _ in set_replies):
                q = json.loads(plain); k = (q.get("m"), (q.get("p") or {}).get("thread", ""))
                if k in set_replies: set_asked[q.get("id")] = k
            if b'"thread.open"' in plain:
                t = json.loads(plain).get("p", {}).get("thread")
                while mode() == f"open:{t}": await asyncio.sleep(0.05)
            if b"thread.entries" in plain and b'"before"' in plain:
                q = json.loads(plain); p = q.get("p", {}); asked[q.get("id")] = p.get("thread")
                with open(os.path.join(d, "pages"), "a") as f: f.write(f"{p.get('thread')} {p.get('before')}\n")
                while mode() in ("hold", f"hold:{p.get('thread')}"): await asyncio.sleep(0.05)
                if mode() == "fail":
                    plain = plain.replace(b"thread.entries", b"thread.entriez")
                    body = bytes(b ^ mask[i & 3] for i, b in enumerate(plain))
        w.write(h + ext + mask + body); await w.drain()


async def down(r, w, room_asked):
    head = await r.readuntil(b"\r\n\r\n"); give(w, head)
    if b" 101 " not in head[:20]: return await pipe(r, w, True)   # a plain request, as /hello
    # Leave HTTP pairing alone but withhold the data socket's hello until the thread is on screen.
    while mode() == "hold-hello": await asyncio.sleep(0.05)
    phones.add(w)
    try:
        while True:
            h, ext, mask, body = await frame(r)
            out_frame = h + ext + mask + body
            msg = None
            if (asked or room_asked or set_asked) and (h[0] & 0x8f) == 0x81 and body[:1] == b"{":
                try: msg = json.loads(body)
                except ValueError: msg = None
            if msg is not None and msg.get("id") in set_asked:
                result = set_replies.get(set_asked.pop(msg.get("id")))
                if result is not None and msg.get("ok") is True:
                    msg["result"] = result
                    out_frame = text(msg)
            if msg is not None and room_asked and msg.get("id") in room_asked:
                room = room_asked.pop(msg.get("id"))
                if msg.get("ok") is True:
                    room_reads[room] = room_reads.get(room, 0) + 1
                    extra = room_extra.get(room)
                    if extra and isinstance(msg.get("result", {}).get("posts"), list):
                        msg["result"]["posts"].append(extra)
                        out_frame = text(msg)
            give(w, out_frame); await w.drain()
            if msg is None or not asked: continue
            thread = asked.pop(msg.get("id"), None)
            for n in range(40) if thread and mode() == "tail" else ():
                e = {"id": f"{thread}-tail{n}", "kind": "assistant", "text": f"Tail {n}: another reply at the end.", "at": 9999999999}
                give(w, text({"t": "d", "k": "entry", "thread": thread, "entry": e})); await w.drain(); await asyncio.sleep(0.008)
    except asyncio.IncompleteReadError as e: w.write(e.partial)
    finally: phones.discard(w)


def text(o):
    t = json.dumps(o).encode()
    return b"\x81" + (bytes([len(t)]) if len(t) < 126 else b"\x7e" + len(t).to_bytes(2, "big") if len(t) < 65536 else b"\x7f" + len(t).to_bytes(8, "big")) + t


async def play(steps):
    for ms, o in steps:
        await asyncio.sleep(ms / 1000)
        for w in list(phones): give(w, text(o))


async def handle(r, w):
    if mode() == "cut": w.close(); return
    rr, rw = await asyncio.open_connection("127.0.0.1", rp)
    live.update((w, rw))
    room_asked = {}
    jobs = [asyncio.ensure_future(up(r, rw, room_asked)), asyncio.ensure_future(down(rr, w, room_asked))]
    await asyncio.wait(jobs, return_when=asyncio.FIRST_COMPLETED)
    for j in jobs: j.cancel()
    await asyncio.gather(*jobs, return_exceptions=True)
    for x in (w, rw): live.discard(x); free.pop(x, None); x.close()


async def control(r, w):
    path = (await r.readline()).decode(errors="replace").split(" ")[1:2]
    path = path[0] if path else ""
    pages = os.path.join(d, "pages")
    if path.startswith("/play?"):
        job = asyncio.ensure_future(play(json.loads(urllib.parse.unquote(path[6:])))); playing.add(job); job.add_done_callback(playing.discard)
    elif path.startswith("/mode/"): open(os.path.join(d, "mode"), "w").write(path[6:])
    elif path.startswith("/reply/"):   # /reply/<method>/<thread>/<result as JSON, percent-encoded>: what the phone is told when it asks that; nothing, the hub's own again
        m, t, body = (path[len("/reply/"):].split("/", 2) + ["", ""])[:3]
        if body: set_replies[(m, t)] = json.loads(urllib.parse.unquote(body))
        else: set_replies.pop((m, t), None)
    elif path.startswith("/net/"): net["kbps"], net["ms"] = (int(x) for x in path[5:].split("/"))
    elif path == "/clear": open(pages, "w").close()
    elif path.startswith("/room-extra/"):
        rest = path[len("/room-extra/"):]
        room, _, body = rest.partition("/")
        note = urllib.parse.unquote(body)
        if note:
            room_extra[room] = {"id": f"{room}-extra", "from": "ada", "text": note, "at": 1790000000}
        else:
            room_extra.pop(room, None)
    out = open(pages).read().encode() if path == "/pages" and os.path.exists(pages) else b""
    if path.startswith("/secret-reads/"): out = str(secret_reads.get(path[len("/secret-reads/"):], 0)).encode()
    elif path == "/room-reads": out = str(sum(room_reads.values())).encode()
    elif path.startswith("/room-reads/"): out = str(room_reads.get(path[len("/room-reads/"):], 0)).encode()
    while (await r.readline()).strip(): pass
    w.write(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %d\r\n\r\n" % len(out) + out); await w.drain(); w.close()


async def main():
    await asyncio.start_server(handle, "127.0.0.1", lp)
    await asyncio.start_server(control, "127.0.0.1", lp + 1, limit=1 << 20)
    while True:
        await asyncio.sleep(0.2)
        if mode() == "cut":
            for x in list(live): x.close()

asyncio.run(main())
