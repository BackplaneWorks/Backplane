#!/usr/bin/env python3
"""The only way out of an eval's sandbox. The sandbox has a network namespace of its own (its loopback is private, the person's hub,
tailnet and LAN are not there), and two halves of a tiny proxy joined by a unix socket:

  outside: `Gate(path).start()`   takes CONNECT host:443 for the hosts in ALLOW and refuses every other
  inside:  netgate.py SOCKET -- CMD...   listens on 127.0.0.1:3128, passes bytes to the socket, runs CMD
"""
import os, socket, subprocess, sys, threading

ALLOW = ("api.anthropic.com", "console.anthropic.com", "platform.claude.com", "claude.ai")
PORT = 3128


def pump(a, b):
    try:
        while (x := a.recv(65536)):
            b.sendall(x)
    except OSError:
        pass
    for s in (a, b):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass


def join(a, b):
    t = threading.Thread(target=pump, args=(a, b), daemon=True)
    t.start()
    pump(b, a)
    t.join()
    a.close()
    b.close()


class Gate:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.bind(str(path))
        self.s.listen(64)
        self.refused = []

    def start(self):
        threading.Thread(target=self.loop, daemon=True).start()
        return self

    def loop(self):
        while True:
            try:
                c, _ = self.s.accept()
            except OSError:
                return
            threading.Thread(target=self.one, args=(c,), daemon=True).start()

    def one(self, c):
        try:
            head = b""
            while b"\r\n\r\n" not in head and len(head) < 16384:
                x = c.recv(4096)
                if not x:
                    return c.close()
                head += x
            verb, target = head.split(b"\r\n", 1)[0].decode().split(" ")[:2]
            host, _, port = target.rpartition(":")
            if verb != "CONNECT" or host not in ALLOW or port != "443":
                self.refused.append(target)
                c.sendall(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                return c.close()
            up = socket.create_connection((host, 443), 30)
            up.settimeout(None)
            c.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            join(c, up)
        except (OSError, ValueError):
            c.close()

    def stop(self):
        self.s.close()


def inside(sock, cmd):
    l = socket.socket()
    l.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    l.bind(("127.0.0.1", PORT))
    l.listen(64)

    def loop():
        while True:
            c, _ = l.accept()
            u = socket.socket(socket.AF_UNIX)
            try:
                u.connect(sock)
            except OSError:
                c.close()
                continue
            threading.Thread(target=join, args=(c, u), daemon=True).start()
    threading.Thread(target=loop, daemon=True).start()
    p = f"http://127.0.0.1:{PORT}"
    return subprocess.call(cmd, env={**os.environ, "HTTPS_PROXY": p, "https_proxy": p, "NO_PROXY": "127.0.0.1,localhost", "no_proxy": "127.0.0.1,localhost"})


if __name__ == "__main__":
    sys.exit(inside(sys.argv[1], sys.argv[3:]))
