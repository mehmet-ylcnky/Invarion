#!/usr/bin/env python3
"""Writes TLC's results as JSON for the presentation (docs/simulations/01-central-vs-local-baseline/tlc.json).

Reads the TLC logs in this folder: the state counts of every *.out, and the counterexample in
estimate.out, reduced to the root ledger r (avail, spent, open reservations). Run it after TLC:

    python3 formal/01-baseline/export_trace.py

Standard library only. Stops if a log is missing or not in the expected format.
"""
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE.parent.parent / "docs/simulations/01-central-vs-local-baseline/tlc.json"
CONFIGS = ["baseline", "baseline-large", "baseline-xl", "estimate"]


def counts(text, name):
    m = re.search(r"(\d+) states generated, (\d+) distinct states found", text)
    d = re.search(r"depth of the complete state graph search is (\d+)", text)
    if not (m and d):
        sys.exit(f"{name}.out: no state counts found")
    return {"config": name, "generated": int(m.group(1)), "distinct": int(m.group(2)), "depth": int(d.group(1)),
            "violated": [v for v in re.findall(r"Invariant (\w+) is violated", text)]}


def root_value(block, var):
    m = re.search(rf"/\\ {var} = (.*?)(?=\n/\\ |\Z)", block, re.S)
    if not m:
        sys.exit(f"estimate.out: no {var} in a state")
    return m.group(1)


def states(text):
    out = []
    for m in re.finditer(r"^State (\d+): <([^>]*)>\n(.*?)(?=^State \d+:|^\d+ states generated|\Z)", text, re.S | re.M):
        block = m.group(3)
        num = lambda var: int(re.search(r"r \|-> (-?\d+)", root_value(block, var)).group(1))
        res_r = re.search(r"r \|-> \{(.*?)\}", root_value(block, "res"), re.S).group(1)
        res = [{"id": int(i), "w": int(w), "held": int(h)}
               for w, i, h in re.findall(r"\[w \|-> (\d+), id \|-> (\d+), r \|-> (\d+)\]", res_r)]
        action = m.group(2).split(" line ")[0]
        out.append({"state": int(m.group(1)), "action": action, "avail": num("avail"), "spent": num("spent"),
                    "res": sorted(res, key=lambda r: r["id"])})
    if not out:
        sys.exit("estimate.out: no counterexample states found")
    return out


def main():
    logs = {}
    for name in CONFIGS:
        path = HERE / f"{name}.out"
        if not path.is_file():
            sys.exit(f"missing {path}; run TLC first (README.md)")
        logs[name] = path.read_text(encoding="utf-8")
    result = {"runs": [counts(logs[n], n) for n in CONFIGS], "counterexample": states(logs["estimate"])}
    OUT.write_text(json.dumps(result, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"wrote {OUT} ({len(result['counterexample'])} counterexample states)")


if __name__ == "__main__":
    main()
