"""Collect blinded answer files and export matched per-probe results."""
import argparse
import csv
import json
from pathlib import Path

from benchmark import score, write_json
from local_model import MODEL, prompt


def collect_local(root, mode, names):
    answers, errors, elapsed = {}, {}, 0
    for i, name in enumerate(names):
        raw = json.loads((root / "local" / f"{mode}-{name}.json").read_text())
        if raw["prompt"] != prompt(root, mode, i):
            raise ValueError(f"mismatched local prompt for {name}")
        elapsed += raw["wall_seconds"]
        result = raw["result"]
        try:
            answer = json.loads(result["response"])
            if not isinstance(answer, dict):
                raise ValueError("expected an object")
            answers[name] = answer
        except ValueError:
            errors[name] = "Generation limit" if result.get("done_reason") == "length" else "Invalid JSON"
    return answers, errors, round(elapsed, 2)


def combine(root, mode, track):
    packet = json.loads((root / f"{mode}.json").read_text())
    names = list(packet["cases"])
    answers, errors, elapsed = {}, {}, None
    if track == "local":
        answers, errors, elapsed = collect_local(root, mode, names)
        label = MODEL
    else:
        label = "Agent" if track == "agent" else "Agent without calculator"
        if track == "static":
            names = names[12:]
        for start in range(0, len(names), 4):
            path = root / (f"static-{mode}.answer.json" if track == "static"
                           else f"{mode}-{1+start//4}.answer.json")
            batch = json.loads(path.read_text())
            if not isinstance(batch, dict) or set(batch) - set(names[start:start+4]):
                raise ValueError(f"unexpected probe IDs in {path}")
            answers.update(batch)
    response = root / f"{track}-{mode}-response.json"
    write_json(response, dict(packet=packet["response"]["packet"], answers=answers))
    result = score(root, response, label, seconds=elapsed)
    result["results"] = {n: result["results"][n] for n in names}
    for key, reason in errors.items():
        result["results"][key]["error"] = reason
        raw = json.loads((root / "local" / f"{mode}-{key}.json").read_text())
        result["results"][key]["raw"] = raw["result"]["response"]
    # Omitted probes already score zero. Only the four assigned cases count in static mode.
    write_json(root / f"{track}-{mode}-score.json", result)
    print(track, mode, result["totals"], flush=True)
    return result


def compare(root, tracks):
    grader = json.loads((root / "grader.json").read_text())
    families = grader["provenance"]["families"]
    runs = [combine(root, mode, track) for track in tracks for mode in ("plain", "assisted")]
    with (root / "comparison.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["probe", "family", "instructions", "query", "expected", "track", "condition",
                         "prediction", "matches", "inputs", "citation_valid", "error",
                         "first_wrong_x", "expected_at_x", "actual_at_x"])
        for name, case in grader["cases"].items():
            query = case["query"]
            truth = grader["truth"][name]
            for attempt in runs:
                if name not in attempt["results"]:
                    continue
                row = attempt["results"][name]
                miss = row["first_mismatch"] or {}
                writer.writerow([name, families[name], len(case["instructions"]), query,
                                 truth[query], attempt["label"], attempt["mode"],
                                 row["answer"].get("prediction"), row["matches"], len(truth),
                                 row["cited"], row["error"], miss.get("x"),
                                 miss.get("expected"), miss.get("actual")])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("tracks", nargs="+", choices=["agent", "static", "local"])
    args = parser.parse_args()
    compare(args.directory, args.tracks)
