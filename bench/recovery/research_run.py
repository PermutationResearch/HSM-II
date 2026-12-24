"""Recorded local inference and immutable grading for the HSM recovery experiment."""
import json
import time
import urllib.request
from itertools import product
from pathlib import Path

from benchmark import grade, write_json
from local_model import SCHEMA
from research_cases import SIZE, digest, load_split

MODES = ("plain", "zword")
BASE = "Infer the integer function carefully and present your solution in the required format."
TASK = """Recover the unsigned ARM64 arithmetic function probe(x) for every integer x=0..4095.
Return JSON with prediction (integer output at the query), rule (a Python function BODY
string, no def, ending in return), offset (one relevant decimal file offset) and hex
(copy the matching instruction bytes verbatim). Use Python integer + - * // % & | ^
~ << >>, comparisons, and/or/not, min/max/abs, if/else, simple name assignments,
return and for i in range(...) up to 64 iterations without nesting. No other calls,
imports, arrays, += or tuples. Shifts 0..63. Use at most 2400 rule characters and
700 AST nodes. Assembly rows give address, decimal offset, bytes, instruction.
Any added pseudocode is an inference."""
OPTIONS = dict(num_ctx=4096, num_predict=320, seed=42, temperature=0)


def message(case, mode, candidate):
    rows = ["{address} {offset} {hex} {asm}".format(**r) for r in case["instructions"]]
    if mode == "zword":
        rows.append(case["zword"]["pseudocode"])
    return "\n".join([TASK, "query="+str(case["query"]), *rows, candidate])


def assess(case, result):
    try:
        answer = json.loads(result["response"])
        if not isinstance(answer, dict):
            raise ValueError()
    except ValueError:
        answer = {}
    g = grade(case, case["truth"], answer)
    g.pop("values")
    if not answer:
        g["error"] = "truncated" if result["done_reason"] == "length" else "invalid JSON"
    # Across the six validation rows even one exact recovery outweighs all partial points.
    g["score"] = (90 * int(g["recovered"]) + 9*g["matches"]/SIZE + int(not g["error"])) / 100
    return g


def feedback(row):
    return {k: row[k] for k in ("mode", "matches", "error", "first_mismatch",
                                "predicted", "cited", "answer")}


class Run:
    def __init__(self, root, model, port):
        self.root = Path(root)
        self.model = model
        self.url = f"http://127.0.0.1:{port}/api/"
        self.record = self.root / "calls"
        self.record.mkdir(exist_ok=True)
        models = self.api("tags")["models"]
        entry = next((m for m in models if m["name"] == model), None)
        if not entry:
            raise ValueError(f"Missing local model {model} at {self.url}")
        self.identity = dict(model=model, digest=entry["digest"], version=self.api("version")["version"])
        self.cases = {}

    def api(self, endpoint, data=None):
        body = json.dumps(data).encode() if data else None
        req = urllib.request.Request(self.url+endpoint, body, {"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=360) as f:
            return json.load(f)

    def generate(self, prompt, schema=SCHEMA, *, purpose, options=OPTIONS):
        payload = dict(model=self.model, prompt=prompt, options=options, stream=False,
                       format=schema, think=False, keep_alive="20m")
        key = digest([self.identity, purpose, payload])
        path = self.record / (key+".json")
        if not path.exists():
            start = time.monotonic()
            result = self.api("generate", payload)
            result.pop("context", None)
            if not result.get("done") or result.get("model") != self.model:
                raise ValueError("Incomplete or misrouted inference")
            if result["prompt_eval_count"] + options["num_predict"] >= options["num_ctx"]:
                raise ValueError(f"Context too small for {purpose}")
            write_json(path, dict(identity=self.identity, purpose=purpose, request=payload,
                                  result=result, seconds=round(time.monotonic()-start, 3)))
            print(purpose, key[:8], result["eval_count"], result["done_reason"], flush=True)
        return key, json.loads(path.read_text())

    def examples(self, split):
        cases = list(load_split(self.root / "cases", split))
        self.cases.update({c["name"]: c for c in cases})
        return list(product([c["name"] for c in cases], MODES))

    def evaluate(self, candidate, example):
        name, mode = example
        case = self.cases[name]
        key, call = self.generate(message(case, mode, candidate), purpose=name+"/"+mode)
        result = call["result"]
        return dict(name=name, mode=mode, family=case["title"], call=key,
                    seconds=call["seconds"], prompt_tokens=result["prompt_eval_count"],
                    output_tokens=result["eval_count"], **assess(case, result))
