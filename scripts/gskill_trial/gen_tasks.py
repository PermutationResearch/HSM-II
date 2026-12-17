#!/usr/bin/env python3
"""Generate SWE-smith-style bug-fix tasks from scripts/meta-harness.

Each candidate is one procedural AST mutation of a non-test module, applied as a
surgical source edit. A candidate becomes a task when it makes between 1 and
--max-f2p previously passing tests fail. Tasks with the same file and failing
set are deduplicated.

    python gen_tasks.py --base BASE --venv VENV --out tasks.json --candidates 400
"""

from __future__ import annotations

import argparse
import ast
import json
import random
import shutil
import tempfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from common import SUITE_DIR, copy_workspace, failure_excerpt, passing, run_suite

_SWAP_CMP = {
    ast.Lt: ast.LtE, ast.LtE: ast.Lt, ast.Gt: ast.GtE, ast.GtE: ast.Gt,
    ast.Eq: ast.NotEq, ast.NotEq: ast.Eq, ast.In: ast.NotIn, ast.NotIn: ast.In,
    ast.Is: ast.IsNot, ast.IsNot: ast.Is,
}


@dataclass
class Mutation:
    file: str
    operator: str
    lineno: int
    end_lineno: int
    col: int
    end_col: int
    original: str
    replacement: str


def _segment_mutation(source: str, rel: str, operator: str, node: ast.AST, replacement: str) -> Mutation | None:
    original = ast.get_source_segment(source, node)
    if original is None or original == replacement:
        return None
    return Mutation(rel, operator, node.lineno, node.end_lineno, node.col_offset, node.end_col_offset, original, replacement)


def enumerate_mutations(source: str, rel: str) -> list[Mutation]:
    tree = ast.parse(source)
    found: list[Mutation] = []
    for node in ast.walk(tree):
        if isinstance(node, ast.Compare) and len(node.ops) == 1 and type(node.ops[0]) in _SWAP_CMP:
            mutated = ast.Compare(node.left, [_SWAP_CMP[type(node.ops[0])]()], node.comparators)
            found.append(_segment_mutation(source, rel, "compare_op", node, ast.unparse(mutated)))
        elif isinstance(node, ast.BoolOp):
            flipped = ast.BoolOp(ast.Or() if isinstance(node.op, ast.And) else ast.And(), node.values)
            found.append(_segment_mutation(source, rel, "bool_op", node, ast.unparse(flipped)))
        elif isinstance(node, ast.If):
            segment = ast.get_source_segment(source, node.test)
            if segment and "\n" not in segment:
                found.append(_segment_mutation(source, rel, "negate_if", node.test, f"not ({segment})"))
        elif isinstance(node, ast.Constant) and type(node.value) is int and 0 <= node.value <= 1000:
            found.append(_segment_mutation(source, rel, "const_int", node, str(node.value + 1)))
        elif isinstance(node, ast.Return) and isinstance(node.value, ast.Constant) and type(node.value.value) is bool:
            found.append(_segment_mutation(source, rel, "return_bool", node.value, str(not node.value.value)))
        elif isinstance(node, ast.BinOp) and type(node.op) in (ast.Add, ast.Sub):
            if isinstance(node.left, ast.Constant) and isinstance(node.left.value, str):
                continue  # string concatenation; Sub would raise TypeError immediately
            swapped = ast.BinOp(node.left, ast.Sub() if isinstance(node.op, ast.Add) else ast.Add(), node.right)
            found.append(_segment_mutation(source, rel, "binop", node, ast.unparse(swapped)))
        elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and len(node.body) > 2:
            for stmt in node.body[1:]:
                if isinstance(stmt, (ast.Assign, ast.AugAssign, ast.Expr)) and stmt.lineno == stmt.end_lineno:
                    if isinstance(stmt, ast.Expr) and isinstance(stmt.value, ast.Constant):
                        continue  # docstring
                    found.append(_segment_mutation(source, rel, "remove_stmt", stmt, "pass"))
    return [m for m in found if m is not None]


def apply_mutation(source: str, mutation: Mutation) -> str:
    lines = source.splitlines(keepends=True)
    # ast offsets are UTF-8 byte offsets; work on encoded lines.
    start_line = lines[mutation.lineno - 1].encode()
    end_line = lines[mutation.end_lineno - 1].encode()
    head = start_line[: mutation.col].decode()
    tail = end_line[mutation.end_col :].decode()
    replaced = head + mutation.replacement + tail
    return "".join(lines[: mutation.lineno - 1]) + replaced + "".join(lines[mutation.end_lineno :])


def problem_statement(f2p_count: int, excerpt: str) -> str:
    noun = "test fails" if f2p_count == 1 else "tests fail"
    return (
        f"Bug report: after a recent change, {f2p_count} {noun} in the `{SUITE_DIR}` suite "
        "that passed before. One of the failures:\n\n"
        f"```\n{excerpt}\n```\n\n"
        "Find and fix the bug in the source code. The tests are correct; do not modify test files."
    )


def evaluate_candidate(base: Path, venv: Path, scratch: Path, base_pass: set[str], mutation: Mutation, index: int, max_f2p: int) -> dict | None:
    workspace = scratch / f"cand-{index}"
    copy_workspace(base, workspace, venv)
    target = workspace / mutation.file
    original_source = target.read_text()
    mutated_source = apply_mutation(original_source, mutation)
    try:
        ast.parse(mutated_source)
    except SyntaxError:
        return None
    target.write_text(mutated_source)
    outcomes, output = run_suite(workspace)
    now_pass = passing(outcomes)
    f2p = sorted(base_pass - now_pass)
    result = None
    if 1 <= len(f2p) <= max_f2p and outcomes:
        result = {
            "file": mutation.file,
            "operator": mutation.operator,
            "line": mutation.lineno,
            "original": mutation.original,
            "replacement": mutation.replacement,
            "mutated_source": mutated_source,
            "FAIL_TO_PASS": f2p,
            "PASS_TO_PASS_count": len(base_pass) - len(f2p),
            "problem_statement": problem_statement(len(f2p), failure_excerpt(output, workspace, f2p)),
        }
    shutil.rmtree(workspace, ignore_errors=True)
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--venv", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--candidates", type=int, default=400)
    parser.add_argument("--max-f2p", type=int, default=20)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()

    scratch = Path(tempfile.mkdtemp(prefix="gskill-gen-", dir=args.out.parent))
    reference = scratch / "reference"
    copy_workspace(args.base, reference, args.venv)
    base_outcomes, _ = run_suite(reference)
    base_pass = passing(base_outcomes)
    print(f"base: {len(base_pass)} passing of {len(base_outcomes)} reported")

    suite = args.base / SUITE_DIR
    mutations: list[Mutation] = []
    for path in sorted(suite.glob("*.py")):
        if path.name.startswith("test_") or path.name == "conftest.py":
            continue
        rel = str(path.relative_to(args.base))
        mutations.extend(enumerate_mutations(path.read_text(), rel))
    rng = random.Random(args.seed)
    rng.shuffle(mutations)
    sample = mutations[: args.candidates]
    print(f"mutation sites: {len(mutations)}; evaluating {len(sample)}")

    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        results = list(pool.map(
            lambda pair: evaluate_candidate(args.base, args.venv, scratch, base_pass, pair[1], pair[0], args.max_f2p),
            enumerate(sample),
        ))

    tasks, seen = [], set()
    for result in results:
        if result is None:
            continue
        key = (result["file"], tuple(result["FAIL_TO_PASS"]))
        if key in seen:
            continue
        seen.add(key)
        result["instance_id"] = f"mh-{len(tasks):03d}-{result['operator']}"
        tasks.append(result)
    args.out.write_text(json.dumps({"base_pass": sorted(base_pass), "tasks": tasks}, indent=1))
    by_op: dict[str, int] = {}
    for task in tasks:
        by_op[task["operator"]] = by_op.get(task["operator"], 0) + 1
    print(f"tasks: {len(tasks)} {by_op}")
    shutil.rmtree(scratch, ignore_errors=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
