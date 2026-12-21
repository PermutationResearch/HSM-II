#!/usr/bin/env python3
"""Search GitHub for exact, multi-line reuse of selected committed files."""
import argparse
import base64
import datetime as dt
import hashlib
import json
import re
import subprocess
import sys
import os
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXCLUDED = {"third_party", "vendor", "node_modules", "target", "claudedocs", "tests", "test", "fixtures", "__tests__", "testdata", "dist", "build", "generated", "examples", "benchmarks", "docs", "tasks", "skills", ".agents", ".claude", "migrations"}
SOURCE_EXTENSIONS = {".rs", ".py", ".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx", ".go", ".c", ".h", ".cpp", ".swift", ".sh"}
TEST_NAME = re.compile(r"(^test_|[._-](test|spec|bench)[._-]|_test\.go$|\.min\.)", re.I)
IDENT = re.compile(r"\b[A-Za-z_][A-Za-z_0-9]{18,}\b")
QUERY_IDENT = re.compile(r"\b[A-Za-z_][A-Za-z_0-9]{7,}\b")
MAX_PUBLIC_CANDIDATES = 50


def run(*args):
    p = subprocess.run(args, cwd=ROOT, capture_output=True, text=True)
    if p.returncode:
        raise RuntimeError(f"{args[0]} failed: {p.stderr.strip()}")
    return p.stdout


def normalize(text):
    return "\n".join(line.strip() for line in text.splitlines() if line.strip())


def select(path, commit):
    parts = Path(path).parts
    if Path(path).is_absolute() or ".." in parts or any(p in EXCLUDED for p in parts):
        raise ValueError(f"excluded or invalid source path: {path}")
    text = run("git", "show", f"{commit}:{path}")
    if "derived from" in text[:3000].lower() or "spdx-filecopyrighttext" in text[:3000].lower():
        raise ValueError(f"review provenance before scanning: {path}")
    # Rust test modules conventionally begin at this marker. Keep the pre-test
    # portion only; files with inline tests or generated code still need review.
    if Path(path).suffix == ".rs":
        text = re.split(r"(?m)^\s*#\s*\[cfg\s*\(\s*test\s*\)\]", text, maxsplit=1)[0]
    lines = text.splitlines()
    candidates = []
    for i in range(len(lines) - 2):
        excerpt = "\n".join(lines[i:i + 3])
        if any(not line.strip() for line in lines[i:i + 3]):
            continue
        if re.search(r"\b(?:test_|assert(?:_eq|_ne)?|describe|it)\b|#\[test\]", excerpt):
            continue
        for word in IDENT.findall(excerpt):
            if word.lower().startswith(("copyright", "https")):
                continue
            candidates.append((word, i + 1, excerpt))
    if not candidates:
        raise ValueError(f"no three-line passage with a distinctive identifier in {path}")
    word, line, excerpt = max(candidates, key=lambda c: (len(c[0]), len(c[2])))
    terms = list(dict.fromkeys(QUERY_IDENT.findall(excerpt)))
    terms = sorted(terms, key=lambda term: (-len(term), term))[:3]
    return {"path": path, "start_line": line, "excerpt": excerpt,
            "sha256": hashlib.sha256(excerpt.encode()).hexdigest(),
            "query_term": word, "query_terms": terms}


def api(endpoint):
    return json.loads(run("gh", "api", "-H", "Accept: application/vnd.github+json", endpoint))


def scan(source, exclude_repo):
    # REST code search uses legacy syntax; term is an identifier, not raw source.
    from urllib.parse import urlencode
    query = " ".join(source.get("query_terms") or [source["query_term"]]) + " in:file"
    issues = []
    matches = []
    items = []
    total = None
    for page in range(1, 11):
        result = api("search/code?" + urlencode({"q": query, "per_page": 100, "page": page}))
        if total is None:
            total = result.get("total_count", 0)
        if result.get("incomplete_results"):
            issues.append(f"GitHub reports incomplete search results on page {page}")
        items.extend(result.get("items", []))
        public_candidates = [item for item in items
                             if item["repository"].get("private") is False
                             and item["repository"]["full_name"].lower() != exclude_repo.lower()]
        if len(public_candidates) > MAX_PUBLIC_CANDIDATES:
            issues.append(f"Candidate limit {MAX_PUBLIC_CANDIDATES} reached; results not fully verified")
            break
        if len(items) >= total or not result.get("items"):
            break
    if total > 1000:
        issues.append(f"GitHub search caps results at 1000 of {total}; refine the query")
    elif len(items) < total:
        issues.append(f"GitHub returned {len(items)} of {total} results")
    checked = 0
    for item in items:
        repo = item["repository"]
        if repo.get("private") is not False or repo["full_name"].lower() == exclude_repo.lower():
            continue
        if checked >= MAX_PUBLIC_CANDIDATES:
            break
        checked += 1
        try:
            blob = api(f"repos/{repo['full_name']}/git/blobs/{item['sha']}")
            if blob.get("encoding") != "base64":
                raise ValueError("unsupported blob encoding")
            data = base64.b64decode(blob["content"], validate=False)
            content = data.decode("utf-8")
            needle = normalize(source["excerpt"])
            normalized_lines = [(n, line.strip()) for n, line in enumerate(content.splitlines(), 1) if line.strip()]
            wanted = needle.splitlines()
            for i in range(len(normalized_lines) - len(wanted) + 1):
                if [line for _, line in normalized_lines[i:i + len(wanted)]] == wanted:
                    matches.append({"repository": repo["full_name"], "path": item["path"],
                                    "url": item["html_url"], "blob_sha": item["sha"],
                                    "blob_sha256": hashlib.sha256(data).hexdigest(),
                                    "start_line": normalized_lines[i][0],
                                    "matched_excerpt": "\n".join(line for _, line in normalized_lines[i:i + len(wanted)])})
        except (RuntimeError, ValueError, KeyError, UnicodeDecodeError) as exc:
            issues.append(f"Unable to verify {repo['full_name']}/{item.get('path', '?')}: {exc}")
    return {"source": source, "query": query, "total_count": total, "results_returned": len(items),
            "candidates_checked": checked, "matches": matches, "issues": issues}


def production_path(path):
    parts = Path(path).parts
    return (Path(path).suffix.lower() in SOURCE_EXTENSIONS
            and not any(part.lower() in EXCLUDED for part in parts)
            and not TEST_NAME.search(Path(path).name))


def save(output, report):
    # A checkpoint survives interruptions and leaves the previous version intact
    # if the new write cannot complete.
    tmp = output.with_suffix(output.suffix + ".tmp")
    tmp.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.replace(tmp, output)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--file", action="append", help="Committed first-party source path; repeat for more files")
    p.add_argument("--ref", default="HEAD")
    p.add_argument("--exclude-repo", default="PermutationResearch/HSM-II")
    p.add_argument("--output", required=True, help="Evidence/checkpoint JSON file")
    p.add_argument("--resume", action="store_true", help="Resume pending files in the existing report")
    p.add_argument("--max-files", type=int, default=10, help="Maximum files attempted per invocation (default 10)")
    args = p.parse_args()
    if args.max_files < 1:
        p.error("--max-files must be positive")
    output = Path(args.output)
    try:
        commit = run("git", "rev-parse", "--verify", f"{args.ref}^{{commit}}").strip()
        if args.resume:
            report = json.loads(output.read_text(encoding="utf-8"))
            if report["source_commit"] != commit or report["exclude_repo"] != args.exclude_repo:
                raise ValueError("resume requires the same commit and excluded repository")
        else:
            if output.exists():
                raise ValueError("output already exists; choose a new file or use --resume")
            tracked = run("git", "ls-tree", "-r", "--name-only", commit).splitlines()
            paths = args.file if args.file else [path for path in tracked if production_path(path)]
            report = {"created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
                      "source_commit": commit, "exclude_repo": args.exclude_repo,
                      "status": "incomplete", "notice": "Potential matches are leads, not proof of copying or infringement.",
                      "selection": "explicit files" if args.file else "tracked production-like source files",
                      "excluded_count": len(tracked) - len(paths) if not args.file else None,
                      "pending": paths, "scans": [], "skipped": [], "errors": []}
            output.parent.mkdir(parents=True, exist_ok=True)
            save(output, report)
        attempted = 0
        while report["pending"] and attempted < args.max_files:
            path = report["pending"][0]
            attempted += 1
            try:
                if not production_path(path):
                    raise ValueError(f"excluded non-production or unsupported path: {path}")
                source = select(path, commit)
            except (RuntimeError, ValueError) as exc:
                report["skipped"].append({"path": path, "reason": str(exc)})
                report["pending"].pop(0)
                save(output, report)
                continue
            try:
                result = scan(source, args.exclude_repo)
            except (RuntimeError, ValueError, KeyError, json.JSONDecodeError) as exc:
                report["errors"].append({"path": path, "error": str(exc), "at": dt.datetime.now(dt.timezone.utc).isoformat()})
                save(output, report)
                break
            report["scans"].append(result)
            report["pending"].pop(0)
            save(output, report)
        report["status"] = "complete" if not report["pending"] and not report["skipped"] and all(not s["issues"] for s in report["scans"]) else "incomplete"
        save(output, report)
        count = sum(len(s["matches"]) for s in report["scans"])
        print(f"{report['status']}: {count} potential matches; {len(report['scans'])} scanned, {len(report['pending'])} pending, {len(report['skipped'])} skipped; evidence: {output}")
        return 0 if report["status"] == "complete" else 1
    except (OSError, ValueError, KeyError, RuntimeError, json.JSONDecodeError) as exc:
        print(f"Unable to run scan: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
