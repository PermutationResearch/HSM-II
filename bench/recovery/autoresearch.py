"""Fixed-budget GEPA search, validation keep/discard loop, then blind paired evaluation."""
import argparse
import json
from importlib.metadata import version
from pathlib import Path

from benchmark import write_json
from research_cases import SEED, digest, prepare
from research_run import BASE, MODES, OPTIONS, SCHEMA, TASK, Run, feedback

GUIDANCE = """Write one reusable short paragraph of advice for a small model solving the
synthetic integer translation task below. It will be appended to each question.
Address failure patterns using a concise method or a miniature unrelated Python
example. Give advice only, under 600 characters. No case-specific answers, commentary
or markdown. The task and grading contract are fixed."""
PROPOSAL = {"type": "object", "properties": {"instruction": {"type": "string"}},
            "required": ["instruction"], "additionalProperties": False}


def signature(root):
    return digest([json.loads((root/"cases"/"manifest.json").read_text()), TASK, SCHEMA, OPTIONS])


def propose(run, context, phase):
    key, call = run.generate(f"{GUIDANCE}\n{TASK}\n{context}", PROPOSAL, purpose=phase)
    try:
        advice = json.loads(call["result"]["response"])["instruction"].strip()
    except (ValueError, KeyError, TypeError, AttributeError):
        advice = ""
    return key, advice if 0 < len(advice) <= 600 else None


def search(run, rounds):
    import gepa.optimize_anything as oa

    root = run.root
    train, validation = run.examples("train"), run.examples("validation")
    config = dict(benchmark=signature(root), model=run.identity, seed=SEED, rounds=rounds,
                  gepa=version("gepa"), baseline=BASE, options=OPTIONS)
    path = root/"protocol.json"
    if (root/"frozen.json").exists():
        raise ValueError("Already frozen. Use a fresh run directory to search again.")
    if path.exists() and json.loads(path.read_text()) != config:
        raise ValueError("Search configuration changed. Start a fresh run.")
    write_json(path, config)
    proposals = []

    def reflect(prompt):
        key, candidate = propose(run, prompt, "gepa-reflection")
        proposals.append(dict(call=key, candidate=candidate))
        return "```\n" + (candidate or BASE) + "\n```"

    def evaluate(candidate, example):
        row = run.evaluate(candidate, example)
        return row["score"], feedback(row)

    # Both arms use a single shared instruction. The optimiser only receives development cases.
    result = oa.optimize_anything(
        seed_candidate=BASE, evaluator=evaluate, dataset=train, valset=validation,
        config=oa.GEPAConfig(
            engine=oa.EngineConfig(seed=SEED, parallel=False, max_candidate_proposals=rounds,
                                   max_metric_calls=6+14*rounds, frontier_type="instance",
                                   acceptance_criterion="improvement_or_equal"),
            reflection=oa.ReflectionConfig(reflection_lm=reflect, reflection_minibatch_size=4)))
    gepa_winner = result.best_candidate
    write_json(root/"gepa.json", dict(proposals=proposals, candidates=result.candidates,
                                     scores=result.val_aggregate_scores, winner=gepa_winner,
                                     calls=result.total_metric_calls))

    def validate(candidate):
        rows = [run.evaluate(candidate, x) for x in validation]
        return dict(instruction=candidate, score=sum(r["score"] for r in rows)/len(rows), rows=rows)

    # Compare fresh proposals on exactly the same validation set; ties keep the incumbent.
    incumbent = validate(gepa_winner)
    history = []
    for i in range(rounds):
        observation = [feedback(r) for r in incumbent["rows"]]
        context = dict(current=incumbent["instruction"], feedback=observation,
                       earlier=[h["candidate"]["instruction"] for h in history if h["candidate"]])
        key, candidate = propose(run, "Try one different change based on the errors. "
                                 "Avoid repeating earlier variants.\n"+json.dumps(context),
                                 f"autoresearch-{i+1}")
        trial = validate(candidate) if candidate else None
        keep = trial is not None and trial["score"] > incumbent["score"]
        history.append(dict(call=key, before=incumbent["score"], candidate=trial, keep=keep))
        if keep:
            incumbent = trial
        write_json(root/"decisions.json", history)
    arms = dict(baseline=BASE, gepa=gepa_winner, autoresearch=incumbent["instruction"])
    # When every selection retains the seed, separately measure a prespecified rejected
    # challenger. It never replaces the winner, even if it does well on the test set.
    if len(set(arms.values())) == 1:
        for record in proposals:
            if record["candidate"] and record["candidate"] != BASE:
                arms["exploratory"] = record["candidate"]
                break
    frozen = dict(benchmark=signature(root), arms=arms, selection=incumbent["score"])
    write_json(root/"frozen.json", frozen)
    print("Frozen", digest(frozen), list(arms), flush=True)


def test(run):
    frozen = json.loads((run.root/"frozen.json").read_text())
    if frozen["benchmark"] != signature(run.root):
        raise ValueError("Frozen benchmark configuration changed")
    frozen_id = digest(frozen)
    key = run.model.replace(":", "-").replace("/", "-")
    path = run.root / f"test-{key}.json"
    record = dict(identity=run.identity, frozen=frozen_id, rows=[])
    if path.exists():
        previous = json.loads(path.read_text())
        if previous["identity"] != run.identity or previous["frozen"] != frozen_id:
            raise ValueError("Frozen candidate or model changed")
    examples = run.examples("test")
    names = list(dict.fromkeys(name for name, _ in examples))
    for i, name in enumerate(names):
        arms = list(frozen["arms"].items())
        if i % 2:
            arms.reverse()
        for j, (arm, instruction) in enumerate(arms):
            modes = MODES if (i+j) % 2 == 0 else MODES[::-1]
            for mode in modes:
                row = run.evaluate(instruction, (name, mode))
                record["rows"].append(dict(arm=arm, **row))
        write_json(path, record)
    print("Completed", run.model, len(set(r["call"] for r in record["rows"])), "unique calls")


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("phase", choices=("prepare", "search", "test"))
    cli.add_argument("directory", type=Path)
    cli.add_argument("--port", type=int, default=11434)
    cli.add_argument("--model", default="qwen2.5-coder:7b")
    cli.add_argument("--zword", default="zword")
    cli.add_argument("--rounds", type=int, default=2)
    args = cli.parse_args()
    if args.phase == "prepare":
        prepare(args.directory/"cases", args.zword)
    elif args.phase == "search":
        if args.rounds < 1:
            cli.error("rounds must be positive")
        search(Run(args.directory, args.model, args.port), args.rounds)
    else:
        test(Run(args.directory, args.model, args.port))


if __name__ == "__main__":
    main()
