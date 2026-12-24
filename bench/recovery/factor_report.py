"""Offline replay, paired factorial contrasts and a self-contained dashboard."""
import csv
import json
import random
import re
from collections import Counter, defaultdict
from itertools import product
from pathlib import Path
from statistics import mean

from benchmark import write_json
from factor_bench import RANDOM_SEED, evaluate_case, freeze, read
from factor_flow import Workflow, execute
from research_cases import digest, load_split

ARMS = {(0, 0): "base", (1, 0): "gepa", (0, 1): "auto", (1, 1): "both"}
SCALES = ["Zword", "Normalization", "Repair", "GEPA", "Autoresearch"]


def replay(root, frozen, cases, record):
    if record["frozen"] != digest(frozen):
        raise ValueError("different freeze")
    flow = Workflow(root, record["identity"])
    grouped = defaultdict(list)
    for row in record["rows"]:
        grouped[row["name"]].append(row)
    if set(grouped) != set(cases):
        raise ValueError("missing or extra cases")
    for name, case in cases.items():
        if grouped[name] != evaluate_case(flow, case, frozen["arms"]):
            raise ValueError(f"replay mismatch on {name}")
    return dict(flow.calls.values())


def paired(index, comparisons, cases, samples):
    effects = []
    gains = losses = 0
    for name in cases:
        changes = [index[name, *b]["exact"]-index[name, *a]["exact"] for a, b in comparisons]
        gains += changes.count(1)
        losses += changes.count(-1)
        effects.append(sum(changes)/len(changes))
    # Resample entire tasks within design strata. Repeated policies never count as new tasks.
    means = sorted(100*sum(effects[j] for j in draw)/len(draw) for draw in samples)
    return dict(pp=round(100*mean(effects), 3), lo=round(means[len(means)//40], 3),
                hi=round(means[-1-len(means)//40], 3), gains=gains, losses=losses,
                pairs=len(cases)*len(comparisons))


def contrasts(index, cases):
    groups = defaultdict(list)
    for i, case in enumerate(cases.values()):
        groups[case["group"]].append(i)
    rng = random.Random(RANDOM_SEED)
    samples = [[i for group in groups.values() for i in rng.choices(group, k=len(group))]
               for _ in range(2000)]

    def key(bits):
        z, n, r, g, a = bits
        return ARMS[g, a], z, n, r

    def effect(label, comparisons):
        return dict(factor=label, **paired(index, comparisons, cases, samples))

    out = []
    for i, label in enumerate(SCALES):
        pairs = []
        for bits in product((0, 1), repeat=5):
            if not bits[i]:
                high = list(bits)
                high[i] = 1
                pairs.append((key(bits), key(high)))
        out.append(effect(label, pairs))
        if i:
            for z in (0, 1):
                out.append(effect(label+(" with Zword" if z else " without Zword"),
                                  [p for p in pairs if p[0][1] == z]))
    for a, b in [("base", "gepa"), ("base", "auto"), ("gepa", "both"),
                 ("auto", "both"), ("matched", "both")]:
        out.append(effect(a+" to "+b, [((a, *t), (b, *t)) for t in product((0, 1), repeat=3)]))
    out.append(effect("Feedback vs blind retry", [(("blind", z, n, 1), ("base", z, n, 1))
                                                  for z, n in product((0, 1), repeat=2)]))
    return out


def condition(index, cases, keys):
    arm, z, n, r = keys
    rows = [index[name, *keys] for name in cases]
    return dict(arm=arm, z=z, n=n, r=r, exact=sum(item["exact"] for item in rows),
                tasks=len(rows), invalid=sum(bool(item["error"]) for item in rows),
                truncated=sum(item["error"] == "truncated" for item in rows),
                retries=sum(len(item["calls"])-1 for item in rows),
                tokens=sum(item["tokens"] for item in rows),
                solved=[row["name"] for row in rows if row["exact"]])


def save_csv(path, rows):
    with path.open("w", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]))
        writer.writeheader()
        for row in rows:
            writer.writerow({k:json.dumps(v) if isinstance(v, list) else v for k,v in row.items()})


def register_check(index, calls, cases):
    """Exploratory first-attempt replay, never used to select a workflow or trigger repairs."""
    for arm, z in product(("base", "auto"), (0, 1)):
        for name, case in cases.items():
            row = index[name, arm, z, 0, 0]
            raw = calls[row["calls"][0]]
            try:
                body = json.loads(raw["response"])["rule"]
            except (ValueError, KeyError, TypeError):
                body = None
            scores = {}
            for w, x in product((0, 1), repeat=2):
                response = raw["response"]
                if w and isinstance(body, str) and re.search(r"\bw0\b", body):
                    response = json.dumps({"rule": "w0 = x\n" + body})
                values, _ = execute(response, raw["done_reason"], x)
                scores[w, x] = int(values == case["truth"])
                if not w and scores[w, x] != index[name, arm, z, x, 0]["exact"]:
                    raise ValueError("first-attempt score disagreement")
            yield dict(arm=arm, z=z, name=name, raw=scores[0, 0], x0=scores[0, 1],
                       w0=scores[1, 0], both=scores[1, 1], call=row["calls"][0])


def report(root):
    frozen = freeze(root)
    cases = {c["name"]: c for c in load_split(root/"cases", "test")}
    results, scores, effects, details, diagnostic = {}, [], [], [], []
    for path in sorted(root.glob("heldout-*.json")):
        record = read(path)
        model = record["identity"]["model"]
        if model in results:
            raise ValueError("duplicate model")
        calls = replay(root, frozen, cases, record)
        index = {(r["name"], r["arm"], r["z"], r["n"], r["r"]):r for r in record["rows"]}
        keys = sorted({k[1:] for k in index})
        totals = [condition(index, cases, key) for key in keys]
        delta = contrasts(index, cases)
        checks = list(register_check(index, calls, cases))
        diagnostic.extend(dict(model=model, **r) for r in checks)
        bindings = []
        for arm, z in product(("base", "auto"), (0, 1)):
            rows = [r for r in checks if r["arm"] == arm and r["z"] == z]
            bindings.append(dict(arm=arm, z=z, **{k:sum(r[k] for r in rows)
                                                  for k in ("raw","x0","w0","both")}))
        scores.extend(dict(model=model, **r) for r in totals)
        effects.extend(dict(model=model, **r) for r in delta)
        details.extend(dict(model=model, title=cases[r["name"]]["title"], **r) for r in record["rows"])
        results[model] = dict(identity=record["identity"], scores=totals, effects=delta,
                              bindings=bindings, calls=len(calls),
                              tokens=sum(v["eval_count"]+v["prompt_eval_count"] for v in calls.values()))
        print(model, len(calls), "unique test calls", len(index), "replayed rows")
        for e in delta:
            if e["factor"] in SCALES:
                print(e["factor"], e["pp"], e["lo"], e["hi"])
    if not results:
        raise ValueError("no held-out data")
    search = Counter()
    for path in sorted((root/"calls").glob("*.json")):
        item = read(path)
        if path.stem != digest([item["identity"], item["purpose"], item["request"]]):
            raise ValueError("logged request changed")
        if not item["purpose"].startswith("test-"):
            search["calls"] += 1
            search["tokens"] += item["result"]["eval_count"]+item["result"]["prompt_eval_count"]
    save_csv(root/"scores.csv", scores)
    save_csv(root/"effects.csv", effects)
    save_csv(root/"cases.csv", details)
    save_csv(root/"register-diagnostic.csv", diagnostic)
    data = dict(frozen=frozen, results=results, development=search,
                tasks={k:[v["title"],v["group"]] for k,v in cases.items()})
    write_json(root/"summary.json", data)
    template = Path(__file__).with_name("factor_dashboard.html").read_text()
    (root/"report.html").write_text(template.replace("__DATA__", json.dumps(data).replace("<","\\u003c")))
