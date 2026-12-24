"""A finite workflow for local arithmetic recovery. No ground truth reaches a solver."""
import json
import re
from functools import lru_cache
from itertools import product

import rules
from research_cases import SIZE, digest
from research_run import OPTIONS

SETTINGS = dict(OPTIONS, num_predict=80)
FORMAT = {"type": "object", "properties": {"rule": {"type": "string"}},
          "required": ["rule"], "additionalProperties": False}
TASK = """Translate this ARM64 unsigned integer function to Python for x in 0..4095.
Input w0 is x. Output is the final w0. Give only a JSON rule string containing
a Python function BODY ending in return. No def, imports or explanation.
Use integer math, // for division, bit operators, comparisons, min/max/abs,
simple assignments or Python conditional expressions. Pseudocode is inferred."""
STRATEGIES = ["Write a short Python body.", """Track the original x separately from temporary registers.
Inline intermediates into one return expression using x. Example format {"rule":"return x + 2"}."""]
SPACE = ["".join(bits) for bits in product("01", repeat=4)]
SEED = SPACE[0]


def evidence(case, zword):
    asm = "\n".join(i["asm"] for i in case["instructions"])
    return asm + ("\n"+case["zword"]["pseudocode"] if zword else "")


def first(case, zword, policy):
    return "\n".join([TASK, evidence(case, zword), STRATEGIES[int(policy[0])]])


def retry(case, zword, policy, previous, error, blind):
    # The tool may be dropped on a retry, never added to an assembly-only cell.
    view = evidence(case, zword and policy[1] == "0")
    hint = "Try again." if blind else "Interpreter feedback: "+error
    advice = ("Replace the entire rule." if policy[3] == "0" else
              "Start with return. Only x is predefined. Replace C syntax with Python and use //.")
    return "\n".join([TASK, view, "Previous attempt: "+previous[:450], hint, advice])


@lru_cache(maxsize=512)
def execute(response, reason, normalized):
    try:
        obj = json.loads(response)
    except ValueError:
        obj = None
    rule = obj.get("rule") if isinstance(obj, dict) else None
    if not isinstance(rule, str):
        return None, "truncated" if reason == "length" else "invalid JSON rule"
    # This is the prospective, fixed equivalent of the earlier post-hoc alias test.
    if normalized and re.search(r"\bx0\b", rule):
        rule = "x0 = x\n" + rule
    try:
        return rules.evaluate(rule, SIZE), None
    except (SyntaxError, ValueError, ArithmeticError, RecursionError, TypeError) as exc:
        return None, str(exc)[:128]


def verify(call, normalized, policy):
    values, error = execute(call["response"], call["done_reason"], normalized)
    if not error and policy[2] == "1" and min(values) == max(values):
        error = "Constant result over the domain. Recheck input dependence."
    return values, error


class Workflow:
    def __init__(self, root, identity, live=None):
        self.root = root
        self.identity = identity
        self.live = live
        self.calls = {}

    def ask(self, name, prompt):
        key = digest([name, prompt])
        if key not in self.calls:
            if self.live:
                ref, item = self.live.generate(prompt, FORMAT, purpose=name, options=SETTINGS)
            else:
                req = dict(model=self.identity["model"], prompt=prompt, options=SETTINGS,
                           stream=False, format=FORMAT, think=False, keep_alive="20m")
                ref = digest([self.identity, name, req])
                item = json.loads((self.root/"calls"/(ref+".json")).read_text())
                if item["request"] != req or item["identity"] != self.identity or item["purpose"] != name:
                    raise ValueError("request evidence mismatch")
            result = item["result"]
            if result["model"] != self.identity["model"] or not result["done"]:
                raise ValueError("incomplete model answer")
            self.calls[key] = ref, result
        return self.calls[key]

    def solve(self, case, policy, zword, normalized, repair, blind=False):
        if policy not in SPACE:
            raise ValueError("unknown policy")
        name = case["name"]
        first_id, initial = self.ask(name, first(case, zword, policy))
        values, issue = verify(initial, normalized, policy)
        refs = [first_id]
        final_error = issue if values is None else None
        tokens = initial["eval_count"] + initial["prompt_eval_count"]
        if repair and issue:
            prompt = retry(case, zword, policy, initial["response"], issue, blind)
            ref, second = self.ask(name, prompt)
            refs.append(ref)
            tokens += second["eval_count"] + second["prompt_eval_count"]
            replacement, err = verify(second, normalized, policy)
            # A failed revision cannot displace a runnable answer.
            if replacement is not None or values is None:
                values = replacement
                final_error = err if values is None else None
        return values, dict(calls=refs, issue=issue, error=final_error, tokens=tokens)

    def score(self, case, policy, zword, normalized, repair, blind=False):
        values, row = self.solve(case, policy, zword, normalized, repair, blind)
        truth = case["truth"]
        count = sum(a == b for a, b in zip(values, truth)) if values is not None else 0
        miss = None
        if values is not None and count < SIZE:
            i = next(i for i, v in enumerate(values) if v != truth[i])
            miss = [i, values[i], truth[i]]
        return dict(name=case["name"], policy=policy, z=zword, n=normalized, r=repair,
                    blind=blind, matches=count, exact=int(count == SIZE), miss=miss, **row)


FACTORS = list(product((0, 1), repeat=3))


def development(flow, case, policy):
    rows = [flow.score(case, policy, *bits) for bits in FACTORS]
    # One extra exact success dominates all partial credit on 48 development cells.
    score = sum(0.99*r["exact"] + 0.009*r["matches"]/SIZE + 0.001*(not r["error"])
                for r in rows) / len(rows)
    info = dict(solved=sum(r["exact"] for r in rows),
                invalid=sum(bool(r["error"]) for r in rows),
                retries=sum(len(r["calls"])-1 for r in rows),
                errors=sorted({r["error"] for r in rows if r["error"]})[:2])
    return score, info
