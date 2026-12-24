"""Our coding agent against plain Claude Code: same model, same tasks, real scripts.

    python3 bench/agent/compare.py [RUNS] [MODEL] [ours|plain|ours,plain]

Uses your Claude login. Works in a new temporary folder, which it leaves for you to read.
"""
import json, os, pathlib, re, shutil, statistics, subprocess, sys, tempfile, time
REPO = pathlib.Path(__file__).resolve().parents[2]
reps = int(sys.argv[1]) if len(sys.argv) > 1 else 3
MODEL = sys.argv[2] if len(sys.argv) > 2 else "haiku"
only = sys.argv[3] if len(sys.argv) > 3 else "ours,plain"
CLAUDE = os.environ.get("CLAUDE_BIN") or shutil.which("claude") or os.environ.get("CLAUDE_CODE_EXECPATH")
tools = REPO / "tools"; run = pathlib.Path(tempfile.mkdtemp(prefix="agent-compare-"))
src = run / "project"; src.mkdir(); print(run)
tree = subprocess.run(["git", "archive", "HEAD", "scripts", "integrations/tern-companyos"], cwd=REPO, check=True, capture_output=True).stdout
subprocess.run(["tar", "-x", "-C", str(src)], input=tree, check=True)
def swap(p, a, b):
    f = src / p; s = f.read_text(); assert s.count(a) == 1, (p, a); f.write_text(s.replace(a, b))
swap("scripts/company-os-tern-usage.mjs", "b.count - a.count", "a.count - b.count")
swap("scripts/migration-version-guard.mjs", "names.length > 1)", "names.length > 2)")
(src / "check").mkdir()
head = "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { spawnSync } from 'node:child_process';\nimport { mkdtempSync, writeFileSync } from 'node:fs';\nimport { tmpdir } from 'node:os';\nimport { join } from 'node:path';\n"
use = """const dir = mkdtempSync(join(tmpdir(), 'use-')); const now = Math.floor(Date.now() / 1000) - 5;
writeFileSync(join(dir, 'a.jsonl'), ['x', 'y', 'y', 'z', 'z', 'z'].map((e) => JSON.stringify({ t: now, e })).join('\\n'));
const run = (...a) => spawnSync(process.execPath, ['scripts/company-os-tern-usage.mjs', '--dir', dir, ...a], { encoding: 'utf8' });
"""
(src / "check/usage.test.mjs").write_text(head + use + "test('most used first', () => assert.deepEqual(JSON.parse(run('--json').stdout).used.map((u) => u.event), ['z', 'y', 'x']));\n")
(src / "check/guard.test.mjs").write_text(head + """test('a pair is refused', () => { const d = mkdtempSync(join(tmpdir(), 'mig-')); for (const n of ['1_a.sql', '1_b.sql', '2_c.sql']) writeFileSync(join(d, n), '');
  const r = spawnSync(process.execPath, ['scripts/migration-version-guard.mjs', '--dir', d], { encoding: 'utf8' }); assert.equal(r.status, 1); assert.match(r.stderr, /1_a.sql, 1_b.sql/); });
""")
(src / "check/top.test.mjs").write_text(head + use + """test('--top N', () => { const s = JSON.parse(run('--json', '--top', '2').stdout); assert.equal(s.used.length, 2); assert.equal(s.total, 6);
  assert.equal(run('--top', '0').status, 2); assert.equal(run('--top', 'x').status, 2); assert.equal(run('--top', '1').stdout.match(/ago$/gm).length, 1); });
""")
git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "core.hooksPath=/dev/null"]
for w in (["init", "-q"], ["add", "-A"], ["commit", "-qm", "start"]): subprocess.run(git + w, cwd=src, check=True, capture_output=True)
TASKS = {"order": ("The report on how the Tern plugin is used lists the least used actions first. The most used should come first.", "check/usage.test.mjs"),
         "pair": ("The guard that should refuse two migration files with the same version lets a pair through.", "check/guard.test.mjs"),
         "top": ("Give the report on how the Tern plugin is used an option --top N: list only the N most used events, in the text and in the JSON. The total still counts all events. Refuse an N that is not a positive whole number, as --days does.", "check/top.test.mjs")}
env = dict(os.environ, CODE_INDEX_BIN=str(tools / "code-index/code-index"), CODE_INDEX_DB=str(run / "index.sqlite"), CHECKOUT_BIN=str(tools / "checkout/checkout"),
           CHECKOUTS_DIR=str(run / "work"), CHECKOUTS_STATE=str(run / "checkouts"), AGENT_STATE=str(run / "state"))
rows = []
for i in range(reps):
    for name, (task, check) in TASKS.items():
        cmd = f"node --test {check}"
        if "ours" in only:
            t = time.time(); r = subprocess.run([str(tools / "agent/agent"), "run", "--model", MODEL, "--budget", "1", "--minutes", "6", "--dir", str(src), "--check", cmd, task], env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL)
            log = re.search(r"^log: +(.*)$", r.stderr, re.M); L = [json.loads(x) for x in open(log[1])] if log else []
            cost = sum(x.get("cost_usd", 0) for x in L); acts = [x["tool"] for x in L if "tool" in x]
            rows.append(("ours", name, r.returncode == 0, time.time() - t, cost, len(acts))); print(*rows[-1][:3], f"{rows[-1][3]:.1f}s ${cost:.4f}", " ".join(acts), "" if r.returncode == 0 else r.stderr[-300:], flush=True)
        if "plain" in only:
            d = run / f"plain-{name}-{i}"; shutil.copytree(src, d)
            t = time.time(); r = subprocess.run([CLAUDE, "-p", "--output-format", "stream-json", "--verbose", "--model", MODEL, "--max-budget-usd", "1", "--setting-sources", "", "--strict-mcp-config", "--permission-mode", "acceptEdits",
                "--allowedTools", "Read,Edit,Write,Grep,Glob,Bash(node --test:*),Bash(node scripts/:*),Bash(grep:*),Bash(ls:*),Bash(cat:*),Bash(git diff:*)", "--", f"{task}\n\n`{cmd}` must pass when you are done."], cwd=d, capture_output=True, text=True, stdin=subprocess.DEVNULL)
            took = time.time() - t; ok = subprocess.run(["node", "--test", check], cwd=d, capture_output=True).returncode == 0
            E = [json.loads(x) for x in r.stdout.splitlines() if x.startswith("{")]
            acts = [c["name"] for e in E if e.get("type") == "assistant" for c in e["message"]["content"] if c.get("type") == "tool_use"]
            cost = sum(e.get("total_cost_usd", 0) for e in E if e.get("type") == "result")
            rows.append(("plain", name, ok, took, cost, len(acts))); print(*rows[-1][:3], f"{took:.1f}s ${cost:.4f}", " ".join(acts), flush=True)
for who in ("ours", "plain"):
    x = [r for r in rows if r[0] == who]
    if x: print(who, f"passed {sum(r[2] for r in x)}/{len(x)}  median {statistics.median(r[3] for r in x):.1f}s  mean ${statistics.mean(r[4] for r in x):.4f}  mean actions {statistics.mean(r[5] for r in x):.1f}")
