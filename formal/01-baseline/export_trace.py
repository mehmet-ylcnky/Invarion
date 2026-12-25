#!/usr/bin/env python3
"""Writes TLC's results as JSON for a study's presentation (docs/simulations/<study>/tlc.json).

    python3 formal/01-baseline/export_trace.py [FOLDER]

FOLDER is a formal model folder, default formal/01-baseline:

- formal/01-baseline -> docs/simulations/01-central-vs-local-baseline/tlc.json, as before: the
  state counts of every config and the estimate.out counterexample reduced to the root ledger r.
- formal/02-partition -> docs/simulations/02-network-partition/tlc.json: every TLC log in the
  folder, in spec01-rerun/ and in bound-search/ (counts, verdict), the smallest overshoot bound
  per mode from bound-search/, and every counterexample in the folder and in spec01-rerun/,
  with each state's variables converted from TLC's notation to JSON.
- formal/03-reclaim -> docs/simulations/03-subagent-crash-reclaim/tlc.json: the same for the
  folder's own logs and the regression reruns in regression/01-baseline and regression/02-partition
  (counts and verdicts only), plus the counterexamples of the folder's own logs.

Standard library only. Stops if a log is missing or not in the expected format.
"""
import json
import re
import sys
from pathlib import Path

FORMAL = Path(__file__).resolve().parent.parent
DOCS = FORMAL.parent / "docs/simulations"


# ---- spec 01 (unchanged output)

SPEC01_CONFIGS = ["baseline", "baseline-large", "baseline-xl", "estimate"]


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


def root_states(text):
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


def export_spec01(folder):
    logs = {}
    for name in SPEC01_CONFIGS:
        path = folder / f"{name}.out"
        if not path.is_file():
            sys.exit(f"missing {path}; run TLC first (README.md)")
        logs[name] = path.read_text(encoding="utf-8")
    result = {"runs": [counts(logs[n], n) for n in SPEC01_CONFIGS], "counterexample": root_states(logs["estimate"])}
    return result, f"{len(result['counterexample'])} counterexample states"


# ---- TLC values -> JSON (used from spec 02 on)

TOKEN = re.compile(r'\s*(<<|>>|\|->|:>|@@|"(?:[^"\\]|\\.)*"|-?\d+|[A-Za-z_][A-Za-z0-9_]*|[\[\]{}(),])')


def tokens(text):
    pos, out = 0, []
    while pos < len(text):
        if text[pos:].strip() == "":
            break
        m = TOKEN.match(text, pos)
        if not m:
            raise ValueError(f"cannot read TLC value at: {text[pos:pos + 40]!r}")
        out.append(m.group(1))
        pos = m.end()
    return out


def parse_value(text):
    """Records, functions (a :> x @@ ...), sequences, sets, strings, integers, booleans and
    model values. Records and functions become objects, sequences and sets lists."""
    toks = tokens(text)
    pos = 0

    def peek():
        return toks[pos] if pos < len(toks) else None

    def take(expected=None):
        nonlocal pos
        tok = peek()
        if tok is None or (expected is not None and tok != expected):
            raise ValueError(f"expected {expected!r}, got {tok!r} in {text[:60]!r}")
        pos += 1
        return tok

    def items(close, item):
        out = []
        if peek() == close:
            take(close)
            return out
        while True:
            out.append(item())
            if peek() == ",":
                take(",")
                continue
            take(close)
            return out

    def key(v):
        return v if isinstance(v, str) else json.dumps(v, separators=(",", ":"))

    def value():
        tok = take()
        if tok == "[":
            def field():
                name = take()
                take("|->")
                return name, value()
            return dict(items("]", field))
        if tok == "{":
            return items("}", value)
        if tok == "<<":
            return items(">>", value)
        if tok == "(":
            fun = {}
            while True:
                k = value()
                take(":>")
                fun[key(k)] = value()
                if peek() == "@@":
                    take("@@")
                    continue
                take(")")
                return fun
        if tok.startswith('"'):
            return json.loads(tok)
        if re.fullmatch(r"-?\d+", tok):
            return int(tok)
        if tok in ("TRUE", "FALSE"):
            return tok == "TRUE"
        return tok  # a model value

    v = value()
    if pos != len(toks):
        raise ValueError(f"unexpected {toks[pos]!r} after a value in {text[:60]!r}")
    return v


def trace(text, name):
    """The counterexample of a log as [{state, action, vars}], or None if the log has none.
    "Stuttering" and "Back to state n" states (liveness) are kept, with no variables."""
    if "The behavior up to this point is:" not in text and "constitutes a counter-example" not in text:
        return None
    out = []
    pattern = r"^State (\d+): (.*?)\n(.*?)(?=^State \d+:|^\d+ states generated|^Finished checking|^Error:|\Z)"
    for m in re.finditer(pattern, text, re.S | re.M):
        head = m.group(2).strip()
        action = head[1:-1].split(" line ")[0] if head.startswith("<") else head
        variables = {}
        for v in re.finditer(r"^/\\ (\w+) = (.*?)(?=^/\\ |\Z)", m.group(3), re.S | re.M):
            try:
                variables[v.group(1)] = parse_value(v.group(2))
            except ValueError as error:
                sys.exit(f"{name}: state {m.group(1)}, variable {v.group(1)}: {error}")
        out.append({"state": int(m.group(1)), "action": action, "vars": variables})
    if not out:
        sys.exit(f"{name}: a counterexample is announced but no states were found")
    return out


def run_summary(text, name):
    gen = re.findall(r"(\d+) states generated, (\d+) distinct states found, (\d+) states left on queue", text)
    depth = re.findall(r"depth of the complete state graph search is (\d+)", text)
    model = re.search(r"^Parsing file .*/([A-Za-z0-9_]+)\.tla", text, re.M)
    if not (gen and depth and model):
        sys.exit(f"{name}: no state counts found (did TLC finish?)")
    generated, distinct, left = map(int, gen[-1])
    violated = re.findall(r"Invariant (\w+) is violated", text) + re.findall(r"Temporal property (\w+) was violated", text)
    ok = "Model checking completed. No error has been found." in text
    if not ok and not violated:
        sys.exit(f"{name}: neither a verdict nor a violation (timeout or error?)")
    return {"config": name, "model": model.group(1), "generated": generated, "distinct": distinct,
            "depth": int(depth[-1]), "complete": left == 0, "violated": violated}


# ---- spec 02

def export_spec02(folder):
    groups = [("", folder), ("spec01-rerun/", folder / "spec01-rerun"), ("bound-search/", folder / "bound-search")]
    runs, traces = [], {}
    for prefix, path in groups:
        logs = sorted(path.glob("*.out"))
        if not logs:
            sys.exit(f"no TLC logs in {path}; run TLC first (README.md)")
        for log in logs:
            name = prefix + log.stem
            text = log.read_text(encoding="utf-8")
            runs.append(run_summary(text, name))
            if prefix != "bound-search/":
                t = trace(text, name)
                if t is not None:
                    traces[name] = t
    # Smallest k per mode: the first k that holds, with every smaller k violated (find-bound.sh).
    bounds = {}
    for mode in ("nocut", "cut"):
        ks = sorted((int(r["config"].rsplit("-k", 1)[1]), r) for r in runs
                    if r["config"].startswith(f"bound-search/{mode}-k"))
        holds = [k for k, r in ks if not r["violated"]]
        if not holds or any(not r["violated"] for k, r in ks if k < holds[0]):
            sys.exit(f"bound-search/{mode}: no smallest k with every smaller k violated")
        bounds[mode] = holds[0]
    result = {"runs": runs, "smallest_overshoot_bound": bounds, "traces": traces}
    return result, f"{len(runs)} runs, {len(traces)} counterexamples, smallest bounds {bounds}"


# ---- spec 03

def export_spec03(folder):
    groups = [("", folder, True), ("regression/01-baseline/", folder / "regression/01-baseline", False),
              ("regression/02-partition/", folder / "regression/02-partition", False)]
    runs, traces = [], {}
    for prefix, path, with_traces in groups:
        logs = sorted(path.glob("*.out"))
        if not logs:
            sys.exit(f"no TLC logs in {path}; run TLC first (README.md)")
        for log in logs:
            name = prefix + log.stem
            text = log.read_text(encoding="utf-8")
            runs.append(run_summary(text, name))
            t = trace(text, name) if with_traces else None
            if t is not None:
                traces[name] = t
    return {"runs": runs, "traces": traces}, f"{len(runs)} runs, {len(traces)} counterexamples"


def export_spec04(folder):
    """Spec 04: spec 03's layout, with study 03's regression logs too."""
    groups = [("", folder, True)] + [(f"regression/{s}/", folder / "regression" / s, False) for s in ("01-baseline", "02-partition", "03-reclaim")]
    runs, traces = [], {}
    for prefix, path, with_traces in groups:
        logs = sorted(path.glob("*.out"))
        if not logs:
            sys.exit(f"no TLC logs in {path}; run TLC first (README.md)")
        for log in logs:
            name = prefix + log.stem
            text = log.read_text(encoding="utf-8")
            runs.append(run_summary(text, name))
            t = trace(text, name) if with_traces else None
            if t is not None:
                traces[name] = t
    return {"runs": runs, "traces": traces}, f"{len(runs)} runs, {len(traces)} counterexamples"


def export_spec05(folder):
    """Spec 05: spec 04's layout, with study 04's regression logs too."""
    groups = [("", folder, True)] + [(f"regression/{s}/", folder / "regression" / s, False) for s in ("01-baseline", "02-partition", "03-reclaim", "04-estimate")]
    runs, traces = [], {}
    for prefix, path, with_traces in groups:
        logs = sorted(path.glob("*.out"))
        if not logs:
            sys.exit(f"no TLC logs in {path}; run TLC first (README.md)")
        for log in logs:
            name = prefix + log.stem
            text = log.read_text(encoding="utf-8")
            runs.append(run_summary(text, name))
            t = trace(text, name) if with_traces else None
            if t is not None:
                traces[name] = t
    return {"runs": runs, "traces": traces}, f"{len(runs)} runs, {len(traces)} counterexamples"


STUDIES = {
    "01-baseline": ("01-central-vs-local-baseline", export_spec01),
    "02-partition": ("02-network-partition", export_spec02),
    "03-reclaim": ("03-subagent-crash-reclaim", export_spec03),
    "04-estimate": ("04-reservation-estimation-error", export_spec04),
    "05-outcome": ("05-uncertain-outcome", export_spec05),
}


def main():
    if len(sys.argv) > 2:
        sys.exit(__doc__)
    folder = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else FORMAL / "01-baseline"
    if folder.name not in STUDIES or not folder.is_dir():
        sys.exit(f"unknown model folder {folder}; known: {', '.join('formal/' + f for f in STUDIES)}")
    study, export = STUDIES[folder.name]
    result, note = export(folder)
    out = DOCS / study / "tlc.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(result, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"wrote {out} ({note})")


if __name__ == "__main__":
    main()
