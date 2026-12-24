"""Build matched native-code puzzles and score bounded arithmetic descriptions."""
import argparse
import ast
import ctypes
import csv
import hashlib
import json
import math
import operator
import platform
import random
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import hard
import rules

DOMAIN = range(256)
INSTRUCTIONS = """For every unsigned probe(x), x is 0..255. Predict its output at query
and describe the entire function with one Python integer expression in x.
Use nonnegative literals, + - * // % < <= > >= == != and a if condition else b.
Use at most 256 characters, 80 syntax nodes and signed 32-bit intermediate values.
Cite one relevant instruction by copying its file offset and hex bytes.
Return only the response object with the placeholders filled. Use null to abstain.
Assembly and bytes are observations. Optional pseudocode is an inference."""


def fixtures(seed):
    rng = random.Random(seed)
    a, b = rng.choice([3, 5, 7, 9]), rng.randint(5, 27)
    cap, step = rng.randint(155, 220), rng.randint(8, 24)
    pivot, bonus = rng.randint(70, 130), rng.randint(8, 38)
    # C source, exact control and a deliberately incomplete control, respectively.
    return [
        (f"(x * {a} + {b}) % 256", f"({b} + {a} * x) % 256", f"x * {a} + {b}"),
        (f"x + {step} > {cap} ? {cap} : x + {step}",
         f"x + {step} if x <= {cap-step} else {cap}", f"x + {step}"),
        (f"x < {pivot} ? x / 2 : (x / 8) * 3 + {bonus}",
         f"x // 2 if x < {pivot} else 3 * (x // 8) + {bonus}", "x // 2"),
    ]


def run(directory, *command):
    return subprocess.check_output(command, cwd=directory, text=True, timeout=45)


def disassemble(directory, library, binary):
    listing = run(directory, "objdump", "-d", library)
    body = re.split(r"(?m)^[0-9a-fA-F]+ <_?probe>:\s*$", listing)
    if len(body) != 2:
        raise ValueError("objdump could not locate probe")
    rows = []
    for line in body[1].strip().splitlines():
        if not line.strip() or line.endswith(">:"):
            break
        match = re.match(r"^\s*([\da-f]+):\s+((?:(?:[\da-f]{8}|[\da-f]{2})\s+)+)(.*)", line)
        if not match:
            raise ValueError(f"unsupported objdump line: {line}")
        address, words, assembly = match.groups()
        # Apple LLVM prints ARM64 instruction words in host order.
        raw = b"".join(bytes.fromhex(w)[::-1] for w in words.split())
        rows.append((int(address, 16), raw, " ".join(assembly.split())))
    code = b"".join(raw for _, raw, _ in rows)
    start = binary.find(code)
    if not code or start < 0 or binary.count(code) != 1:
        raise ValueError("cannot uniquely verify probe bytes in library")
    return [dict(address=hex(address), offset=start + address - rows[0][0], hex=raw.hex(), asm=asm)
            for address, raw, asm in rows]


def compile_probe(directory, source, zword, *, size=256):
    path = directory / "sample"
    flag = "-dynamiclib" if sys.platform == "darwin" else "-shared"
    body = source if size > 256 else f"return {source};"
    (directory / "probe.c").write_text(f"unsigned probe(unsigned x) {{ {body} }}\n")
    flags = ["-fno-unroll-loops", "-fno-tree-vectorize", "-fno-tree-slp-vectorize"] if size > 256 else []
    run(directory, "cc", "-O2", *flags, flag, "-fPIC", "probe.c", "-o", path)
    binary = path.read_bytes()
    digest = hashlib.sha256(binary).hexdigest()
    rows = disassemble(directory, path, binary)
    probe = ctypes.CDLL(str(path)).probe
    probe.argtypes, probe.restype = [ctypes.c_uint], ctypes.c_uint
    case = dict(sha256=digest, instructions=rows)
    if zword:
        data = json.loads(run(directory, zword, "decompile", path, "probe"))
        if data["binary_id"] != digest:
            raise ValueError("Zword returned a different binary ID")
        case["zword"] = dict(status=data["status"], pseudocode=data["pseudocode"])
    return case, [probe(x) for x in range(size)]


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


def build(out, seed, zword, difficult=False):
    if zword and "/" in zword:
        zword = str(Path(zword).resolve())
    cases, truth, controls = {}, {}, {"exact": {}, "partial": {}}
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        version = run(root, zword, "--version").strip() if zword else None
        compiler = run(root, "cc", "--version").splitlines()[0]
        if difficult:
            suite = [(body, oracle, None, title) for title, body, oracle in hard.fixtures(seed) + hard.challenge(seed)]
            controls.pop("partial")
        else:
            suite = [(*item, None) for item in fixtures(seed)]
        queries = random.Random(seed + 1)
        for i, (source, exact, partial, title) in enumerate(suite, 1):
            name = f"probe-{i:02}"
            directory = root / name
            directory.mkdir()
            case, outputs = compile_probe(directory, source, zword, size=4096 if difficult else 256)
            if difficult:
                case["nodes"] = 1400 if i > 12 else 700
                if rules.evaluate(exact, 4096, case["nodes"]) != outputs:
                    raise ValueError(f"{name} failed reference check")
                case["query"] = queries.randrange(4096)
            else:
                case["query"] = 11 + i
            cases[name], truth[name] = case, outputs
            row = case["instructions"][0]
            for key, rule in [("exact", exact), ("partial", partial)]:
                if key not in controls:
                    continue
                controls[key][name] = dict(prediction=outputs[case["query"]], rule=rule,
                                           offset=row["offset"], hex=row["hex"])
    out.mkdir(parents=True, exist_ok=False)
    provenance = dict(seed=seed, architecture=platform.machine(), compiler=compiler, zword=version)
    if difficult:
        provenance["families"] = dict(zip(cases, [item[3] for item in suite]))
    write_json(out / "grader.json", dict(provenance=provenance, cases=cases, truth=truth))
    for mode in ["plain", "assisted"] if version else ["plain"]:
        public = {name: {k: v for k, v in case.items() if mode == "assisted" or k != "zword"}
                  for name, case in cases.items()}
        packet = dict(task=hard.TASK if difficult else INSTRUCTIONS, architecture=platform.machine(), cases=public)
        packet_id = hashlib.sha256(json.dumps(packet, sort_keys=True).encode()).hexdigest()
        response = dict(packet=packet_id, answers={
            name: dict(prediction=None, rule=None, offset=None, hex=None) for name in cases})
        write_json(out / f"{mode}.json", dict(**packet, response=response))
        if difficult:
            for start in range(0, len(cases), 4):
                lines = [hard.TASK.replace("700 AST", "1400 AST") if start >= 12 else hard.TASK, platform.machine()]
                for name in list(public)[start:start+4]:
                    probe = public[name]
                    lines.append(f"{name} query={probe['query']}")
                    lines.extend("{address} {offset} {hex} {asm}".format(**row)
                                 for row in probe["instructions"])
                    if "zword" in probe:
                        lines.extend([probe["zword"]["status"], probe["zword"]["pseudocode"]])
                (out / f"{mode}-{start//4+1}.txt").write_text("\n".join(lines)+"\n")
        if mode == "plain":
            for key, answers in controls.items():
                write_json(out / f"control-{key}.json", dict(packet=packet_id, answers=answers))


ARITHMETIC = {ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul,
              ast.FloorDiv: operator.floordiv, ast.Mod: operator.mod}
COMPARE = {ast.Eq: operator.eq, ast.NotEq: operator.ne, ast.Lt: operator.lt,
           ast.LtE: operator.le, ast.Gt: operator.gt, ast.GtE: operator.ge}


def interpret(node, x):
    if isinstance(node, ast.Name) and node.id == "x":
        return x
    if isinstance(node, ast.Constant) and type(node.value) is int:
        value = node.value
    elif isinstance(node, ast.BinOp) and type(node.op) in ARITHMETIC:
        value = ARITHMETIC[type(node.op)](interpret(node.left, x), interpret(node.right, x))
    elif isinstance(node, ast.Compare) and len(node.ops) == 1 and type(node.ops[0]) in COMPARE:
        return int(COMPARE[type(node.ops[0])](interpret(node.left, x), interpret(node.comparators[0], x)))
    elif isinstance(node, ast.IfExp):
        return interpret(node.body if interpret(node.test, x) else node.orelse, x)
    else:
        raise ValueError("unsupported expression")
    if not -(2**31) <= value < 2**31:
        raise ValueError("out of range")
    return value


def evaluate(rule):
    if not isinstance(rule, str) or not 0 < len(rule) <= 256:
        raise ValueError("missing or oversized rule")
    expr = ast.parse(rule, mode="eval").body
    allowed = (ast.Name, ast.Load, ast.Constant, ast.BinOp, ast.Compare, ast.IfExp,
               *ARITHMETIC, *COMPARE)
    for index, node in enumerate(ast.walk(expr)):
        if index >= 80 or not isinstance(node, allowed):
            raise ValueError("unsupported syntax or rule too complex")
        if isinstance(node, ast.Name) and node.id != "x":
            raise ValueError("unknown variable")
        if isinstance(node, ast.Constant) and (type(node.value) is not int or node.value >= 2**31):
            raise ValueError("invalid literal")
        if isinstance(node, ast.Compare) and len(node.ops) != 1:
            raise ValueError("chained comparison")
    return [interpret(expr, x) for x in DOMAIN]


def grade(case, truth, answer):
    prediction = answer.get("prediction")
    correct = type(prediction) is int and prediction == truth[case["query"]]
    cited = any(type(answer.get("offset")) is int and answer["offset"] == row["offset"]
                and answer.get("hex") == row["hex"] for row in case["instructions"])
    rule = answer.get("rule")
    try:
        values = rules.evaluate(rule, len(truth), case.get("nodes", 700), case.get("bits", 96),
                                case.get("shift", 63)) if len(truth) > 256 else evaluate(rule)
        error = None
    except (SyntaxError, ValueError, ArithmeticError, RecursionError) as exc:
        values, error = [None] * len(truth), str(exc)
    matches = sum(a == b for a, b in zip(values, truth))
    first = next((dict(x=i, expected=a, actual=b) for i, (a, b) in enumerate(zip(truth, values))
                  if a != b and not error), None)
    return dict(predicted=correct, cited=cited, recovered=matches == len(truth), matches=matches,
                first_mismatch=first,
                answer=answer, values=values, error=error)


def score(root, submission, label, seconds=None, usd=None):
    grader = json.loads((root / "grader.json").read_text())
    response = json.loads(submission.read_text())
    for mode in ("plain", "assisted"):
        path = root / f"{mode}.json"
        if path.exists() and json.loads(path.read_text())["response"]["packet"] == response["packet"]:
            break
    else:
        raise ValueError("response does not match a packet in this build")
    answers = response["answers"]
    if not isinstance(answers, dict) or set(answers) - set(grader["cases"]):
        raise ValueError("expected an object keyed by known probe IDs")
    if not all(isinstance(answer, dict) for answer in answers.values()):
        raise ValueError("each answer must be an object")
    results = {name: grade(case, grader["truth"][name], answers.get(name, {}))
               for name, case in grader["cases"].items()}
    totals = {k: sum(row[k] for row in results.values()) for k in ("predicted", "recovered", "cited")}
    return dict(label=label, mode=mode, packet=response["packet"], seconds=seconds, usd=usd,
                totals=totals, results=results)


def metric(text):
    value = float(text)
    if not math.isfinite(value) or value < 0:
        raise argparse.ArgumentTypeError("expected a finite nonnegative number")
    return value


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    commands = cli.add_subparsers(dest="action", required=True)
    make = commands.add_parser("build", help="compile original probes into a fresh directory")
    make.add_argument("directory", type=Path)
    make.add_argument("--hard", action="store_true", help="16 multi-stage probes over 4096 inputs")
    make.add_argument("--seed", type=int, default=42)
    make.add_argument("--zword", metavar="CLI", help="also generate a Zword-assisted packet")
    check = commands.add_parser("score", help="score a response and print JSON")
    check.add_argument("directory", type=Path)
    check.add_argument("submission", type=Path)
    check.add_argument("--label", required=True)
    check.add_argument("--seconds", type=metric)
    check.add_argument("--usd", type=metric)
    board = commands.add_parser("report", help="compare scored attempts as offline HTML")
    board.add_argument("directory", type=Path)
    board.add_argument("scores", type=Path, nargs="+")
    board.add_argument("--choices", type=Path, help="include the separate four-choice CSV")
    args = cli.parse_args()
    if args.action == "build":
        build(args.directory, args.seed, args.zword, args.hard)
    elif args.action == "score":
        result = score(args.directory, args.submission, args.label, args.seconds, args.usd)
        print(json.dumps(result, allow_nan=False))
    else:
        grader = json.loads((args.directory / "grader.json").read_text())
        runs = [json.loads(path.read_text()) for path in args.scores]
        for attempt in runs:
            packet = args.directory / f"{attempt['mode']}.json"
            if attempt["mode"] not in ("plain", "assisted") or not packet.exists() or (
                    json.loads(packet.read_text())["response"]["packet"] != attempt["packet"]):
                raise ValueError("cannot compare scores from a different build")
        if args.choices:
            with args.choices.open(newline="") as stream:
                choices = list(csv.DictReader(stream))
            if [row["probe"] for row in choices] != list(grader["cases"]):
                raise ValueError("choice probes do not match the report")
            for row in choices:
                name = row["probe"]
                query = grader["cases"][name]["query"]
                if int(row[row["key"]]) != grader["truth"][name][query]:
                    raise ValueError("choice key differs from the compiled output")
            grader["choices"] = choices
        data = json.dumps(dict(**grader, runs=runs), allow_nan=False).replace("<", "\\u003c")
        print(Path(__file__).with_name("report.html").read_text().replace("__PAYLOAD__", data))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        sys.exit(f"benchmark: {error}")
