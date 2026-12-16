#!/usr/bin/env python3
"""Linux mapping census. No paths, command lines or mapping addresses in output."""
from collections import Counter, defaultdict
from pathlib import Path
import json
import re
import sys


def kib(text, names):
    data = {}
    for line in text.splitlines():
        key, _, rest = line.partition(":")
        if key in names:
            data[names[key]] = int(rest.split()[0]) * 1024
    return data


def mappings(pid):
    root = Path("/proc") / str(pid)
    binary = str((root / "exe").readlink())
    split = defaultdict(Counter)
    large = []
    names = {"Rss": "rss", "Pss": "pss", "Private_Dirty": "private_dirty", "Anonymous": "anon"}
    # Mapping groups partition smaps. Per-VMA Pss is rounded to KiB by Linux.
    for line in (root / "smaps").read_text().splitlines():
        if re.match(r"^[0-9a-f]+-[0-9a-f]+ ", line):
            fields = line.split(maxsplit=5)
            path = fields[5] if len(fields) > 5 else ""
            start, end = (int(n, 16) for n in fields[0].split("-"))
            flags = fields[1]
            if path == binary:
                group = "executable_" + flags
            elif not path or path.startswith("[anon"):
                if flags == "rw-p":
                    group = "unnamed_large" if end-start >= 65536 else "unnamed_small"
                else:
                    group = "unnamed_other"
            elif path.startswith("["):
                group = path.strip("[]")
            elif re.search("nvidia|vulkan|libdrm|dri/|libGL|libEGL|libgbm", path, re.I):
                group = "graphics"
            elif re.search("libX|libxcb|libwayland|libxkb", path):
                group = "display"
            elif ".so" in path:
                group = "other_lib"
            else:
                group = "other"
            if group == "unnamed_large":
                large.append({"size": end-start})
            split[group]["count"] += 1
            split[group]["size"] += end-start
            continue
        key, _, rest = line.partition(":")
        if key in names:
            size = int(rest.split()[0]) * 1024
            split[group][names[key]] += size
            if group == "unnamed_large" and key == "Rss":
                large[-1]["rss"] = size
    groups = {key: row["rss"] for key, row in split.items()}
    rollup = kib((root / "smaps_rollup").read_text(), dict(names, Pss_Anon="pss_anon",
                 Pss_File="pss_file", Pss_Shmem="pss_shmem"))
    status = kib((root / "status").read_text(), {"VmHWM": "vm_hwm", "RssAnon": "rss_anon",
                 "RssFile": "rss_file", "RssShmem": "rss_shmem", "VmRSS": "vm_rss"})
    return dict(pid=int(pid), rss=sum(groups.values()), groups=groups, split=split,
                unnamed_top=sorted(large, key=lambda v: (-v["rss"], -v["size"]))[:10],
                rollup=rollup, **status)


if __name__ == "__main__":
    for arg in sys.argv[1:]:
        print(json.dumps(mappings(int(arg)), sort_keys=True))
