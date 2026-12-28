#!/usr/bin/env python3
"""Refresh surfaces/tree from the hub's source: what a Claude thread is really given (system prompt, tool list).

  scripts/cargo-q build --offline --bin backplane-hub      (in native/host)
  evals/agent/dump.py [path/to/backplane-hub]

It runs `backplane-hub --harness-audit --dump-dir` (a hub on a temp home; no agent, no model). AGENTS.md and the KiStack skills are
read from the repository at run time, so they need no dump.
"""
import json, os, re, subprocess, sys, tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
ROOT = "/home/user/work/project"


def main():
    hub = sys.argv[1] if len(sys.argv) > 1 else str(REPO / "native/host/target/debug/backplane-hub")
    tree = HERE / "surfaces/tree"
    tree.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP") or None) as d:
        p = subprocess.run([hub, "--harness-audit", "--dump-dir", d], capture_output=True, text=True, env={**os.environ, "TMPDIR": d, "BACKPLANE_NO_UPDATE": "1"})
        d = Path(d)
        if p.returncode and not (d / "coding.frontier.txt").exists():
            sys.exit(p.stdout[-2000:] + p.stderr[-2000:])
        read = lambda n: (d / n).read_text()
        for mode in ("coding", "kicad", "uberbot"):
            t = read(f"{mode}.frontier.txt").replace("/home/user/projects/demo", ROOT)
            t = re.sub(r"/home/user/\.backplane/kistack|/home/user/\.backplane-gpui/kistack", "/home/user/.plugins/kistack", t)
            (tree / f"system.{'bot' if mode == 'uberbot' else mode}.md").write_text(t + "\n")
        bot = json.loads(read("claude.tools.bot.json"))
        for mode in ("coding", "kicad"):
            tools = json.loads(read(f"claude.tools.{mode}.json"))
            (tree / f"tools.{mode}.json").write_text(json.dumps(tools, indent=1, ensure_ascii=False) + "\n")
            if mode == "coding":
                have = {t["name"] for t in tools}
                (tree / "tools.bot.json").write_text(json.dumps(tools + [t for t in bot if t["name"] not in have], indent=1, ensure_ascii=False) + "\n")
        (tree / "describe.json").write_text(read("claude.describe.json") + "\n")
        (tree / "guide.kicad.md").write_text(read("claude.guide.kicad.md"))
    print("surfaces/tree:", ", ".join(f"{f.name} {f.stat().st_size}" for f in sorted(tree.iterdir())))


if __name__ == "__main__":
    main()
