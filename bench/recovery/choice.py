"""Separate balanced four-choice diagnostic for the local prediction task."""
import argparse
import csv
import json
import random
from collections import Counter
from pathlib import Path

from benchmark import write_json
from local_model import MODEL, prompt, request

LETTERS = "ABCD"


def questions(grader):
    rng = random.Random(grader["provenance"]["seed"])
    keys = list(LETTERS * (len(grader["cases"]) // 4))
    rng.shuffle(keys)
    for name, key in zip(grader["cases"], keys, strict=True):
        truth = grader["truth"][name]
        query = grader["cases"][name]["query"]
        correct = truth[query]
        choices = rng.sample(sorted(set(truth) - {correct}), 3)
        choices.insert(LETTERS.index(key), correct)
        yield name, key, choices


def run(root, replay):
    folder = root / "choice"
    folder.mkdir(exist_ok=True)
    grader = json.loads((root / "grader.json").read_text())
    raw = json.loads((root / "local/manifest.json").read_text())
    if not replay:
        installed = next(m for m in request("tags")["models"] if m["name"] == MODEL)
        if installed["digest"] != raw["digest"]:
            raise ValueError("local model changed")
    options = dict(raw["options"], num_predict=12)
    schema = {"type": "string", "enum": list(LETTERS)}
    rows = []
    for i, (name, key, choices) in enumerate(questions(grader)):
        row = [name, key, *choices]
        answers = {}
        for mode in (["assisted", "plain"] if i % 2 == 0 else ["plain", "assisted"]):
            _, data = prompt(root, mode, i).split("\nprobe-", 1)
            question = ("Predict the unsigned integer result of this arm64 function on the query input. "
                        "Any pseudocode is an inference. Select the letter of the correct output.\n"
                        "probe-" + data + "\n" +
                        "   ".join(f"{k} = {v}" for k, v in zip(LETTERS, choices)) +
                        "\nAnswer with the single letter A, B, C or D.")
            path = folder / f"{mode}-{name}.json"
            if not path.exists() and not replay:
                result = request("generate", dict(model=MODEL, prompt=question, stream=False,
                                                  format=schema, options=options))
                result.pop("context", None)
                write_json(path, dict(prompt=question, options=options, format=schema, result=result))
            saved = json.loads(path.read_text())
            if saved["prompt"] != question or saved["options"] != options or saved["format"] != schema:
                raise ValueError("question or settings changed")
            try:
                value = json.loads(saved["result"]["response"])
            except ValueError:
                value = None
            answers[mode] = value if value in list(LETTERS) else "invalid"
        rows.append([*row, answers["plain"], answers["assisted"]])
        print(name, key, answers, flush=True)
    with (root / "choice.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["probe", "key", *LETTERS, "plain", "assisted"])
        writer.writerows(rows)
    for i, mode in enumerate(["plain", "assisted"]):
        print(mode, sum(row[1] == row[6+i] for row in rows), Counter(row[6+i] for row in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--replay", action="store_true", help="only rescore saved model outputs")
    args = parser.parse_args()
    run(args.directory, args.replay)
