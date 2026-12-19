"""Measure a frontier hardware MCP schema snapshot. Never save schema contents."""
import argparse
import json
from pathlib import Path

import tiktoken


def read(directory):
    result = []
    for path in sorted(directory.glob("*.json")):
        tool = json.loads(path.read_text())
        schema = tool.get("inputSchema", tool.get("parameters"))
        if not schema or "name" not in tool:
            raise ValueError("expected a directory of MCP tool definitions")
        item = dict(name=tool["name"], description=tool.get("description", ""), inputSchema=schema)
        if "_meta" in tool:
            item["_meta"] = tool["_meta"]
        result.append(item)
    if not result:
        raise ValueError("empty schema directory")
    return result


def measure(tools):
    payload = json.dumps({"tools": tools}, separators=(",", ":"))
    return {"tools": len(tools), "bytes": len(payload), "o200k": len(enc.encode_ordinary(payload))}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("backplane", type=Path)
    parser.add_argument("--parts", type=Path)
    args = parser.parse_args()
    enc = tiktoken.get_encoding("o200k_base")
    full = read(args.backplane)
    other = read(args.parts) if args.parts else []
    spec = json.loads((Path(__file__).resolve().parents[2] /
                       "native/host/src/agents/discovery.json").read_text())
    def project(key):
        core = [dict(t) for t in full if t["name"] in spec[key]]
        assert len(core) == len(spec[key]), "expected a hardware catalog with all core tools"
        if key == "withParts":
            for t in core:
                t["description"] = spec["partsHelp"].get(t["name"], t["description"])
        return core + spec["tools"]

    print(json.dumps({"baseline": measure(full + other), "backplane": measure(full),
                      "compact": measure(project("core")),
                      "combined": measure(project("withParts") + other) if other else None},
                     indent=2))
