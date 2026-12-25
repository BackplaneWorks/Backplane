#!/usr/bin/env python3
"""Print a saved run as a short story: show.py RAW_DIR/CASE.TRIAL.jsonl [chars]"""
import json, sys
from pathlib import Path
sys.dont_write_bytecode = True
from run import transcript

n = int(sys.argv[2]) if len(sys.argv) > 2 else 400
calls, texts, final = transcript(Path(sys.argv[1]))
for x in calls:
    print(f"> {x['tool']} {json.dumps(x['input'], ensure_ascii=False)[:n]}\n  {'ERROR ' if x['error'] else ''}{x['result'][:n]}")
print("\n" + ((final or {}).get("result") or "(no result)"))
