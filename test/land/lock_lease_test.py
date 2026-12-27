"""bp-lock.sh against a stand-in hub: its lease is renewed by the clock, a lock is made sure of before the command starts, and one lost while it runs is said.

    python3 test/land/lock_lease_test.py [CASE...]     BP_LOCK_SH=DIR/SHELL: the shell to run it with (default: sh)"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile
import threading
import time

SCRIPT = Path(__file__).resolve().parents[2] / 'scripts/bp-lock.sh'
SHELL = os.environ.get('BP_LOCK_SH', 'sh').split()
HELD, OTHER = {'held': True, 'position': 0}, {'held': False, 'position': 1, 'holder': 'pid:2@there:x'}
LOST = 'bp-lock: the lock fixture was given to somebody else while this ran; its result may be mixed with theirs'


class Hub(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        op = self.path.rsplit('/', 1)[1]
        with self.server.lock:
            n = sum(c[0] == op for c in self.server.calls)
            self.server.calls.append((op, body, time.monotonic()))
        answer = self.server.answer(op, n, body)  # None: no answer
        try:
            self.send_response(200 if answer is not None else 503)
            self.end_headers()
            self.wfile.write(json.dumps(answer or {}, separators=(',', ':')).encode())
        except OSError:
            pass

    def log_message(self, *args):
        pass


class Ran:
    """One run of the helper: exit code, both outputs, stderr's lines with the time each came, and the calls the hub got."""

    def __init__(self, answer, command, timeout=20, **env):
        with tempfile.TemporaryDirectory() as home, ThreadingHTTPServer(('127.0.0.1', 0), Hub) as server:
            server.calls, server.lock, server.answer, server.daemon_threads = [], threading.Lock(), answer, True
            threading.Thread(target=server.serve_forever, args=(0.02,), daemon=True).start()
            env = dict(os.environ, BACKPLANE_LOCK_HOME=home, BACKPLANE_LOCK_DIR=home, TMPDIR=home,
                       BACKPLANE_LOCK_URL=f'http://127.0.0.1:{server.server_port}', **{'BP_LOCK_EVERY': '1', 'BP_LOCK_DOWN': '2', **env})
            p = subprocess.Popen([*SHELL, str(SCRIPT), 'fixture', '--', 'sh', '-c', command], stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, text=True)
            self.err, late = [], threading.Timer(timeout, p.kill)
            reader = threading.Thread(target=lambda: self.err.extend((line.rstrip('\n'), time.monotonic()) for line in p.stderr))
            late.start(); reader.start(); self.out = p.stdout.read(); reader.join(); self.code = p.wait(); late.cancel()
            self.calls = server.calls; server.shutdown()
            self.left = [str(x) for x in Path(home).glob('bp-lock-client.*')]

    def ops(self): return [c[0] for c in self.calls]
    def lines(self): return [line for line, _ in self.err]
    def __repr__(self): return f'exit {self.code}, out {self.out!r}, err {self.lines()}, calls {self.ops()}'


def waits(op, n, **more):
    """A hub where somebody else has the lock at first, and the second status finds it ours."""
    return more.get(op, {'acquire': OTHER, 'status': OTHER if n < 1 else HELD, 'renew': HELD}.get(op, {}))


def renewed_by_the_clock_while_status_blocks():
    done = []
    def hub(op, n, body):
        if op == 'status': time.sleep(4); done.append(time.monotonic()); return HELD
        return OTHER if op == 'acquire' or not done else HELD
    r = Ran(hub, 'echo ran')
    before = [c for c in r.calls if c[0] == 'renew' and c[2] < done[0]]
    assert 2 <= len(before) <= 4, f'{len(before)} renewals in 4 s, one a second is right: {r}'
    assert not any(c[1]['wait'] for c in r.calls if c[0] == 'renew'), 'a renewal must not wait in the hub: its answer is needed now'
    assert (r.code, r.out) == (0, 'ran\n'), r


def the_clock_runs_from_the_first_call():
    def hub(op, n, body):
        if op == 'acquire': time.sleep(4); return OTHER
        if op == 'status': time.sleep(5 if n == 0 else 0); return HELD
        return OTHER if op == 'renew' and n == 0 else HELD
    r = Ran(hub, 'echo ran', BP_LOCK_EVERY='4')
    first = next((c[2] for c in r.calls if c[0] == 'renew'), 99e9) - r.calls[0][2]
    assert first < 7, f'the lease runs from the start of a call that took 4 s; first renewed after {first:.1f} s: {r}'


def the_folder_of_a_waiting_helper_stays_in_use():
    def hub(op, n, body):
        if op == 'status': time.sleep(5)
        return OTHER if op == 'acquire' else HELD
    r = Ran(hub, """python3 -c 'import glob, os, time; print(time.time() - os.path.getmtime(glob.glob(os.environ["TMPDIR"] + "/bp-lock-client.*/owner.pid")[0]) < 4)'""")
    assert r.out == 'True\n', f'nothing in it was written since it was made, and the janitor takes the oldest unused first: {r}'


def not_ours_after_the_grant_goes_back_to_waiting():
    def hub(op, n, body):
        if op == 'renew': return OTHER if n == 0 else HELD
        return waits(op, n) if op != 'status' else HELD
    r = Ran(hub, 'echo ran', BP_LOCK_EVERY='60')
    assert r.ops()[:5] == ['acquire', 'status', 'renew', 'status', 'renew'], r
    assert (r.code, r.out) == (0, 'ran\n') and not any('while this ran' in x for x in r.lines()), r


def no_answer_after_the_grant_is_asked_again():
    r = Ran(lambda op, n, body: (None if n < 1 else HELD) if op == 'renew' else waits(op, n), 'echo ran', BP_LOCK_EVERY='60', BP_LOCK_DOWN='10')
    assert r.ops().count('renew') == 2 and (r.code, r.out) == (0, 'ran\n'), r


def a_hub_that_stays_away_after_the_grant_starts_nothing():
    r = Ran(lambda op, n, body: None if op == 'renew' else waits(op, n), 'echo ran', BP_LOCK_EVERY='60')
    assert r.out == '' and r.code == 1 and any('hub disappeared' in x for x in r.lines()), r


def given_away_is_said_at_once_and_last():
    r = Ran(lambda op, n, body: HELD if op == 'acquire' else {'renew': OTHER, 'release': {'released': False}}.get(op, {}), 'sleep 4; echo out; echo last words >&2; exit 17')
    assert (r.code, r.out) == (17, 'out\n'), r
    assert r.lines() == [LOST, 'last words', LOST], r
    assert r.err[1][1] - r.err[0][1] > 1, f'said while it ran, not when it ended: {r.err}'


def taken_back_and_ours_again_is_said_too():
    r = Ran(lambda op, n, body: HELD if op == 'acquire' else {'renew': dict(HELD, requeued=n == 0), 'release': {'released': True}}.get(op, {}), 'sleep 3; exit 17')
    want = 'bp-lock: the hub had taken the lock fixture back while this ran; somebody else may have had it, and its result may be mixed with theirs'
    assert (r.code, r.lines()) == (17, [want, want]), r


def lost_since_the_last_renewal_is_said_at_the_end():
    r = Ran(lambda op, n, body: HELD if op == 'acquire' else {'released': False} if op == 'release' else {}, 'exit 17', BP_LOCK_EVERY='60')
    assert r.code == 17 and len(r.lines()) == 1 and 'taken the lock fixture back while this ran' in r.lines()[0], r


def no_answer_while_it_runs_is_not_called_lost():
    r = Ran(lambda op, n, body: HELD if op == 'acquire' else None if op == 'renew' else {'released': True}, 'sleep 4; exit 17')
    assert r.code == 17 and len(r.lines()) == 1, r
    assert 'did not answer' in r.lines()[0] and 'not known' in r.lines()[0] and 'guard' not in r.lines()[0], r


def a_lock_held_throughout_says_nothing():
    r = Ran(lambda op, n, body: {'released': True} if op == 'release' else HELD, 'sleep 3; echo out; exit 17')
    assert (r.code, r.out, r.lines(), r.left) == (17, 'out\n', [], []), r
    assert r.ops().count('renew') <= 3 and r.ops()[-2:] == ['cancel', 'release'], r


CASES = [renewed_by_the_clock_while_status_blocks, the_clock_runs_from_the_first_call, the_folder_of_a_waiting_helper_stays_in_use, not_ours_after_the_grant_goes_back_to_waiting, no_answer_after_the_grant_is_asked_again,
         a_hub_that_stays_away_after_the_grant_starts_nothing, given_away_is_said_at_once_and_last, taken_back_and_ours_again_is_said_too,
         lost_since_the_last_renewal_is_said_at_the_end, no_answer_while_it_runs_is_not_called_lost, a_lock_held_throughout_says_nothing]

if __name__ == '__main__':
    todo = [c for c in CASES if not sys.argv[1:] or c.__name__ in sys.argv[1:]]
    failed = []

    def one(case):
        try: case(); print(f'ok    {case.__name__}', flush=True)
        except Exception as e: failed.append(case); print(f'FAIL  {case.__name__}: {type(e).__name__}: {e}'[:700], flush=True)

    threads = [threading.Thread(target=one, args=(c,)) for c in todo]  # each has a hub and a home of its own
    for t in threads: t.start()
    for t in threads: t.join()
    print(f'{len(todo) - len(failed)} of {len(todo)} passed'); sys.exit(bool(failed) or not todo)
