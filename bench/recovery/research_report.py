"""Offline replay, paired deltas and a standalone report for recovery experiments."""
import argparse
import csv
import json
from pathlib import Path

from autoresearch import signature
from benchmark import grade, write_json
from research_cases import SIZE, digest, load_split
from research_run import MODES, OPTIONS, SCHEMA, assess, message


def read(path):
    return json.loads(path.read_text())


def replay(root, frozen, run, cases):
    if run["frozen"] != digest(frozen):
        raise ValueError("Test record has a different freeze")
    arms = frozen["arms"]
    expected = {(arm, mode, name) for arm in arms for mode in MODES for name in cases}
    for row in run["rows"]:
        name, mode, arm = row["name"], row["mode"], row["arm"]
        if (arm, mode, name) not in expected:
            raise ValueError("Duplicate or unknown test row")
        expected.remove((arm, mode, name))
        case = cases[name]
        call = read(root/"calls"/(row["call"]+".json"))
        identity = run["identity"]
        req = call["request"]
        if (digest([identity, name+"/"+mode, req]) != row["call"]
                or call["identity"] != identity or req["model"] != identity["model"]
                or req["options"] != OPTIONS or req["format"] != SCHEMA
                or req["prompt"] != message(case, mode, arms[arm])):
            raise ValueError("Test evidence or inference configuration changed")
        grade = assess(case, call["result"])
        if any(row[k] != v for k, v in grade.items()):
            raise ValueError("Stored score differs from offline replay")
    if expected:
        raise ValueError(f"Incomplete test run, missing {len(expected)} rows")


def contrast(rows, before, after):
    def solved(condition):
        return {r["name"] for r in rows if (r["arm"], r["mode"]) == condition and r["recovered"]}
    a, b = solved(before), solved(after)
    return dict(before="/".join(before), after="/".join(after), delta=len(b)-len(a),
                gains=sorted(b-a), losses=sorted(a-b))


def alias_diagnostic(rows, cases):
    """Post-hoc sensitivity analysis only. Keep raw responses and frozen scores intact."""
    for row in rows:
        case = cases[row["name"]]
        rule = row["answer"].get("rule")
        matches = row["matches"]
        if isinstance(rule, str) and "x0" in rule:
            answer = dict(row["answer"], rule="x0 = x\n" + rule)
            matches = grade(case, case["truth"], answer)["matches"]
        row["alias_matches"] = matches


def summarize(rows, arms):
    scores, changes = [], []
    for arm in arms:
        for mode in MODES:
            group = [r for r in rows if r["arm"] == arm and r["mode"] == mode]
            scores.append(dict(arm=arm, mode=mode, cases=len(group),
                               exact=sum(r["recovered"] for r in group),
                               alias_exact=sum(r["alias_matches"] == SIZE for r in group),
                               predicted=sum(r["predicted"] for r in group),
                               cited=sum(r["cited"] for r in group),
                               invalid=sum(bool(r["error"]) for r in group),
                               match_percent=round(100*sum(r["matches"] for r in group)/len(group)/SIZE, 2),
                               input_tokens=sum(r["prompt_tokens"] for r in group),
                               output_tokens=sum(r["output_tokens"] for r in group)))
            if arm != "baseline":
                changes.append(contrast(rows, ("baseline", mode), (arm, mode)))
            if arm == "autoresearch":
                changes.append(contrast(rows, ("gepa", mode), (arm, mode)))
        changes.append(contrast(rows, (arm, "plain"), (arm, "zword")))
    return dict(scores=scores, changes=changes, unique_calls=len({r["call"] for r in rows}))


def report(root):
    frozen = read(root/"frozen.json")
    if frozen["benchmark"] != signature(root):
        raise ValueError("Benchmark signature changed")
    cases = {case["name"]: case for case in load_split(root/"cases", "test")}
    results = {}
    for path in sorted(root.glob("test-*.json")):
        run = read(path)
        replay(root, frozen, run, cases)
        alias_diagnostic(run["rows"], cases)
        model = run["identity"]["model"]
        results[model] = dict(**summarize(run["rows"], frozen["arms"]), rows=run["rows"])
    if not results:
        raise ValueError("No completed test runs")
    with (root/"scores.csv").open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["model", *next(iter(results.values()))["scores"][0].keys()])
        for model, data in results.items():
            for row in data["scores"]:
                writer.writerow([model, *row.values()])
                print(model, row["arm"], row["mode"], row["exact"], row["match_percent"], flush=True)
    with (root/"cases.csv").open("w", newline="") as f:
        columns = ["arm", "mode", "name", "family", "matches", "alias_matches", "error",
                   "predicted", "cited", "call"]
        writer = csv.writer(f)
        writer.writerow(["model", *columns])
        for model, data in results.items():
            for row in data["rows"]:
                writer.writerow([model, *(row[k] for k in columns)])
    write_json(root/"summary.json", {m: {k: v for k, v in d.items() if k != "rows"}
                                     for m, d in results.items()})
    data = dict(results=results, frozen=frozen, protocol=read(root/"protocol.json"),
                query={k: [c["query"], c["truth"][c["query"]]] for k,c in cases.items()})
    template = Path(__file__).with_name("research_report.html").read_text()
    (root/"report.html").write_text(template.replace("__DATA__", json.dumps(data).replace("<", "\\u003c")))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    report(parser.parse_args().directory)
