"""Paired recovery trial. Train on development data, freeze policies, then score."""
import argparse
import json
import random
from importlib.metadata import version
from pathlib import Path

from benchmark import write_json
from factor_cases import prepare
from factor_flow import FACTORS, FORMAT, SEED, SETTINGS, SPACE, Workflow, development
from research_cases import digest, load_split
from research_run import Run

ROUNDS = 4
RANDOM_SEED = 86017
DESCRIPTION = """Select a new four-bit policy for recovering synthetic arithmetic rules.
Bit 1 switches from direct translation to tracking input and inlining one return expression.
Bit 2 drops inferred pseudocode on retries to check the assembly independently.
Bit 3 also retries constant outputs. Bit 4 adds targeted Python and input-binding advice on retry.
Zeros leave those switches off. Use the feedback to maximize exact recovery across all
eight combinations of evidence, alias handling and repair. Pick one allowed code."""


def read(path):
    return json.loads(path.read_text())


def contract(root):
    source = Path(__file__).parent
    return dict(manifest=digest(read(root/"cases"/"manifest.json")), settings=SETTINGS,
                response=FORMAT, rounds=ROUNDS, seed=RANDOM_SEED,
                sources={p:digest((source/p).read_text()) for p in
                         ("factor_bench.py", "factor_cases.py", "factor_flow.py", "rules.py",
                          "research_run.py", "research_cases.py")})


def auto_search(seed, evaluate, rounds):
    """Try untested one-switch neighbors, accepting only better development scores."""
    history = []
    incumbent, score = seed, evaluate(seed)
    seen = {seed}
    for i in range(rounds):
        choices = sorted(set(SPACE)-seen, key=lambda p: (
            sum(a != b for a, b in zip(p, incumbent)),
            tuple(int(p[j] == incumbent[j]) for j in (0, 3, 1, 2))))
        policy = choices[0]
        seen.add(policy)
        value = evaluate(policy)
        keep = value > score
        history.append(dict(step=i+1, parent=incumbent, before=score, policy=policy, value=value, keep=keep))
        if keep:
            incumbent, score = policy, value
    return incumbent, history


def search(run):
    import gepa.optimize_anything as oa

    root = run.root
    if (root/"frozen.json").exists() or list(root.glob("heldout-*.json")):
        raise ValueError("Selection is closed")
    protocol = dict(contract=contract(root), model=run.identity, gepa=version("gepa"))
    path = root/"protocol.json"
    if path.exists() and read(path) != protocol:
        raise ValueError("Search protocol changed")
    write_json(path, protocol)
    flow = Workflow(root, run.identity, run)
    train, validation = (list(load_split(root/"cases", s)) for s in ("train", "validation"))
    proposals, metrics = [], {}

    def evaluate(candidate, example):
        if candidate not in SPACE:
            raise ValueError(f"invalid GEPA candidate {candidate!r}")
        key = example["name"]+"/"+candidate
        if key not in metrics:
            metrics[key] = development(flow, example, candidate)
        return metrics[key]

    def validate(policy):
        return sum(evaluate(policy, c)[0] for c in validation)/len(validation)

    def reflection(prompt):
        remaining = sorted(set(SPACE)-{SEED}- {r["policy"] for r in proposals})
        schema = dict(type="object", required=["policy"], additionalProperties=False,
                      properties={"policy": dict(type="string", enum=remaining)})
        text = DESCRIPTION+"\n"+prompt+"\n"+DESCRIPTION+"\nAllowed codes: "+", ".join(remaining)
        key, call = run.generate(text, schema, purpose="reflect-"+str(len(proposals)), options=SETTINGS)
        policy = json.loads(call["result"]["response"])["policy"]
        if policy not in remaining:
            raise ValueError("Invalid reflection")
        proposals.append(dict(policy=policy, call=key))
        return "```\n"+policy+"\n```"

    n = len(train)
    config = oa.GEPAConfig(
        engine=oa.EngineConfig(seed=RANDOM_SEED, parallel=False, max_candidate_proposals=ROUNDS,
                               max_metric_calls=len(validation)+ROUNDS*(2*n+len(validation)),
                               frontier_type="instance", acceptance_criterion="improvement_or_equal"),
        reflection=oa.ReflectionConfig(reflection_lm=reflection, reflection_minibatch_size=n))
    result = oa.optimize_anything(seed_candidate=SEED, evaluator=evaluate,
                                  dataset=train, valset=validation, config=config)
    winner = result.best_candidate
    gepa = dict(proposals=proposals, candidates=result.candidates, scores=result.val_aggregate_scores,
                winner=winner, calls=result.total_metric_calls)
    write_json(root/"gepa.json", gepa)
    auto, alone = auto_search(SEED, validate, ROUNDS)
    stacked, after = auto_search(winner, validate, ROUNDS)
    matched, longer = auto_search(SEED, validate, ROUNDS*2)
    arms = dict(base=SEED, gepa=winner, auto=auto, both=stacked, matched=matched)
    scores = {arm:validate(code) for arm, code in arms.items()}
    search_log = dict(auto=alone, both=after, matched=longer, metrics=metrics)
    write_json(root/"decisions.json", search_log)
    frozen = dict(protocol=digest(protocol), gepa=digest(gepa), decisions=digest(search_log),
                  arms=arms, validation=scores, blind_control="base")
    write_json(root/"frozen.json", frozen)
    print("Frozen", digest(frozen), arms, scores, flush=True)


def freeze(root):
    protocol = read(root/"protocol.json")
    frozen = read(root/"frozen.json")
    if (protocol["contract"] != contract(root) or frozen["protocol"] != digest(protocol)
            or frozen["gepa"] != digest(read(root/"gepa.json"))
            or frozen["decisions"] != digest(read(root/"decisions.json"))):
        raise ValueError("Frozen source, workflow or selection evidence changed")
    return frozen


def cells(arms):
    for label, policy in arms.items():
        for bits in FACTORS:
            yield label, policy, *bits, False
    for z in (0, 1):
        for n in (0, 1):
            yield "blind", SEED, z, n, 1, True


def evaluate_case(flow, case, arms):
    jobs = list(cells(arms))
    random.Random(str(RANDOM_SEED)+case["name"]).shuffle(jobs)
    return [dict(arm=label, **flow.score(case, *params)) for label, *params in jobs]


def test(run):
    root = run.root
    frozen = freeze(root)
    searcher = read(root/"protocol.json")["model"]
    if run.model == searcher["model"] and run.identity != searcher:
        raise ValueError("Search model changed")
    flow = Workflow(root, run.identity, run)
    path = root/("heldout-"+run.model.replace(":", "-").replace("/", "-")+".json")
    record = dict(identity=run.identity, frozen=digest(frozen), rows=[])
    if path.exists():
        old = read(path)
        if old["identity"] != run.identity or old["frozen"] != record["frozen"]:
            raise ValueError("Model identity or freeze changed")
    cases = list(load_split(root/"cases", "test"))
    random.Random(RANDOM_SEED).shuffle(cases)
    for i, case in enumerate(cases):
        record["rows"].extend(evaluate_case(flow, case, frozen["arms"]))
        write_json(path, record)
        print("finished", i+1, "of", len(cases), "unique calls", len(flow.calls), flush=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("phase", choices=["prepare", "search", "test", "report"])
    cli.add_argument("directory", type=Path)
    cli.add_argument("--port", type=int, default=11434)
    cli.add_argument("--model", default="qwen2.5-coder:7b")
    cli.add_argument("--zword", default="zword")
    args = cli.parse_args()
    root = args.directory
    if args.phase == "prepare":
        prepare(root, args.zword)
    elif args.phase == "report":
        from factor_report import report
        report(root)
    else:
        run = Run(root, args.model, args.port)
        (test if args.phase == "test" else search)(run)


if __name__ == "__main__":
    main()
