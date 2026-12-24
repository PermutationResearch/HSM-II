"""Score one triage answer against key.json and print JSON.

where: the address lies inside a function that contains the changed behaviour.
what:  the value matches the modified interpreter's output exactly, after
       trimming surrounding whitespace and one pair of surrounding quotes.

    python3 score.py OUT/key.json answer.json --label NAME [--seconds S] [--tokens T]
"""
import argparse
import bisect
import json
import sys
from pathlib import Path


def normalize(value):
    if value is None:
        return None
    text = str(value).strip()
    if len(text) >= 2 and text[0] == text[-1] and text[0] in "'\"":
        text = text[1:-1]
    return text


def parse_address(value):
    try:
        return int(str(value).strip(), 16)
    except (TypeError, ValueError):
        return None


def locate(functions, address):
    """Return the key function whose [start, end) contains address, or None."""
    spans = sorted((start, end, name) for name, (start, end) in functions.items())
    index = bisect.bisect_right([start for start, _, _ in spans], address) - 1
    if index >= 0 and address < spans[index][1]:
        return spans[index][2]
    return None


def grade(key, answers):
    results = {}
    for question in key["questions"]:
        answer = answers.get(question["id"]) or {}
        address = parse_address(answer.get("address"))
        landed = locate(key["functions"], address) if address is not None else None
        results[question["id"]] = {
            "where": landed in question["functions"],
            "what": normalize(answer.get("value")) == question["value"],
            "landed_in": landed,
            "answer": answer,
        }
    totals = {k: sum(r[k] for r in results.values()) for k in ("where", "what")}
    totals["both"] = sum(r["where"] and r["what"] for r in results.values())
    return totals, results


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("key", type=Path)
    cli.add_argument("answer", type=Path)
    cli.add_argument("--label", required=True)
    cli.add_argument("--seconds", type=float)
    cli.add_argument("--tokens", type=int)
    args = cli.parse_args()
    key = json.loads(args.key.read_text())
    answers = json.loads(args.answer.read_text())
    if not isinstance(answers, dict) or not all(isinstance(v, (dict, type(None))) for v in answers.values()):
        raise ValueError("expected an object keyed by question ID with object values")
    totals, results = grade(key, answers)
    print(json.dumps({"label": args.label, "seconds": args.seconds, "tokens": args.tokens,
                      "totals": totals, "results": results}))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit(f"score: {error}")
