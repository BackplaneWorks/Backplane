"""Run bp-lock against a loopback stand-in, collecting both output pipes."""
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import os
import subprocess
import tempfile
import threading
import time


class Hub(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        self.server.calls.append(self.path)
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"held":true}')

    def log_message(self, *args):
        pass


def capture(script):
    with tempfile.TemporaryDirectory() as home, HTTPServer(('127.0.0.1', 0), Hub) as server:
        server.calls = []
        thread = threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True)
        thread.start()
        env = dict(os.environ, BACKPLANE_LOCK_HOME=home, TMPDIR=home,
                   BACKPLANE_LOCK_URL=f'http://127.0.0.1:{server.server_port}')
        try:
            start = time.monotonic()
            result = subprocess.run(['sh', script, 'fixture', '--', 'sh', '-c',
                                     'echo out; echo err >&2; exit 17'],
                                    capture_output=True, env=env, timeout=5)
            elapsed = time.monotonic() - start
            assert result.returncode == 17, result
            assert (result.stdout, result.stderr) == (b'out\n', b'err\n'), result
            assert server.calls == ['/lock/acquire', '/lock/cancel', '/lock/release']
            assert not list(Path(home).glob('bp-lock-client.*'))
            return elapsed
        finally:
            server.shutdown()
            thread.join()


if __name__ == '__main__':
    elapsed = capture(Path(__file__).resolve().parents[2] / 'scripts/bp-lock.sh')
    print(f'captured result in {elapsed:.3f}s')
