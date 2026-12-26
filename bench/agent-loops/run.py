#!/usr/bin/env python3
"""Compare coding agents on the same bug reports.

  run.py --verify                      prove every hidden test fails before and passes after the fix
  run.py --out DIR [--tasks a,b] [--agents persist] [--repeats N] [--jobs N] [--total-usd N]
  run.py --out DIR --agents persist,roboomp,omp,code-agent    all four on one model, through one omp login
  run.py --out DIR --agents code-agent,claude --model haiku    our agent and plain Claude Code, on your Claude login
  run.py --out DIR --agents code-agent --model qwen3:8b --url http://127.0.0.1:11434/v1    our agent on a local model
  run.py --report DIR                  rebuild the table from the saved records

`oc persist` and roboomp get the same omp. All agents compared get the same model, thinking level, report, visible check, time
limit and spending limit. Their work is scored here with tests they never see.
"""

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
TASKS = HERE / "tasks"
HOME = Path.home()
ROBOOMP_PYTHON = Path(os.environ.get("ROBOOMP_PYTHON", HOME / "hsm-stack/roboomp-venv/bin/python"))
AGENTS = ("persist", "roboomp", "omp", "code-agent")
ON_CLAUDE = ("code-agent", "claude")
TOOLS = HERE.parents[1] / "tools"
CODE_AGENT = (os.environ.get("AGENT_BIN") or str(TOOLS / "agent/agent"), "run")
DEFAULT_MODEL, THINKING = "openai-codex/gpt-6-luna", "high"
RUN_USD, RUN_MINUTES = 0.25, 10
LOCAL_URL = ""
# The provider refused the account. That says nothing about the agent, so it is never scored.
ACCOUNT_ERROR = re.compile(r"\b(401|402|403|429)\b|insufficient.balance|usage limit|quota", re.I)
GIT_ENV = {f"GIT_{role}_{field}": value for role in ("AUTHOR", "COMMITTER")
           for field, value in (("NAME", "bench"), ("EMAIL", "bench@example.invalid"))}


def git(cwd, *args):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True,
                          env=os.environ | GIT_ENV).stdout


def check_command(task):
    return (TASKS / task / "check").read_text().strip()


def score(task, tree):
    """Run the original and hidden tests on a copy of `tree`, ignoring the agent's own tests."""
    test_dir = "tests" if (TASKS / task / "repo/tests").is_dir() else "test"
    with tempfile.TemporaryDirectory() as temp:
        copy = Path(temp) / "tree"
        shutil.copytree(tree, copy, ignore=shutil.ignore_patterns(".git", "node_modules", "__pycache__"))
        shutil.rmtree(copy / test_dir, ignore_errors=True)
        shutil.copytree(TASKS / task / "repo" / test_dir, copy / test_dir)
        shutil.copytree(TASKS / task / "hidden", copy, dirs_exist_ok=True)
        try:
            done = subprocess.run(["bash", "-c", check_command(task)], cwd=copy, capture_output=True, text=True,
                                  timeout=60)
        except subprocess.TimeoutExpired:
            return False, "the tests did not finish within 60 s"
        return done.returncode == 0, (done.stdout + done.stderr)[-3000:]


def verify():
    failed = False
    for task in task_names():
        with tempfile.TemporaryDirectory() as temp:
            tree = Path(temp) / "tree"
            shutil.copytree(TASKS / task / "repo", tree)
            visible = subprocess.run(["bash", "-c", check_command(task)], cwd=tree, capture_output=True).returncode == 0
            before = score(task, tree)[0]
            shutil.copytree(TASKS / task / "solution", tree, dirs_exist_ok=True)
            after = score(task, tree)[0]
        ok = visible and not before and after
        failed |= not ok
        print(f"{'ok ' if ok else 'BAD'} {task}: visible={visible} hidden before={before} after={after}")
    return failed


def task_names():
    return sorted(path.name for path in TASKS.iterdir() if path.is_dir())


def usage(work):
    """Add up what omp recorded for every model reply in this run, side sessions included."""
    total = {"usd": 0.0, "replies": 0, "input": 0, "cached": 0, "output": 0, "models": [], "accounts": [], "refused": None}
    for path in work.rglob("*.jsonl"):
        for line in path.read_text(errors="replace").splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            # Helper calls (memory, rules) are logged on their own, outside the messages.
            message = entry if entry.get("type") == "model_usage" else entry.get("message") or {}
            spent = message.get("usage")
            if not spent:
                continue
            # A reply after a refusal means the retry worked, so only the last one counts.
            error = message.get("errorMessage") or ""
            if message is not entry:
                total["refused"] = error if ACCOUNT_ERROR.search(error) else None
            total["usd"] += (spent.get("cost") or {}).get("total") or 0
            total["replies"] += 1
            for name, key in (("input", "input"), ("cached", "cacheRead"), ("output", "output")):
                total[name] += spent.get(key) or 0
            model = f"{message.get('provider')}/{message.get('model')}"
            if model not in total["models"]:
                total["models"].append(model)
            # omp's own number for the login it used, so a switch to another account shows up.
            account = message.get("credentialId")
            if account is not None and account not in total["accounts"]:
                total["accounts"].append(account)
    total["usd"] = round(total["usd"], 6)
    return total


def claude_usage(work):
    """What the two agents on Claude recorded about cost and replies."""
    total = {"usd": 0.0, "replies": 0, "refused": None}
    for path in work.rglob("*.jsonl"):
        for line in path.read_text(errors="replace").splitlines():
            entry = json.loads(line) if line.startswith("{") else {}
            total["usd"] += entry.get("cost_usd") or entry.get("total_cost_usd") or 0
            total["replies"] += "tool" in entry or entry.get("type") == "assistant"
            trouble = entry.get("trouble") or (entry.get("result") if entry.get("is_error") else "") or ""
            if ACCOUNT_ERROR.search(trouble):
                total["refused"] = trouble
    total["usd"] = round(total["usd"], 6)
    return total


def run_one(agent, task, repeat, model, keep):
    work = Path(tempfile.mkdtemp(prefix="loop-")).resolve()
    seed = work / "project"
    shutil.copytree(TASKS / task / "repo", seed)
    git(seed, "init", "-q", "-b", "main")
    git(seed, "add", "-A")
    git(seed, "commit", "-qm", "Initial version")
    check = check_command(task)
    title, _, body = (TASKS / task / "issue.md").read_text().removeprefix("# ").partition("\n")
    body = f"{body.strip()}\n\nThe tests run with `{check}`."

    # Local model names can include namespaces such as "org/model".
    if (agent == "code-agent" and LOCAL_URL) or (agent in ON_CLAUDE and "/" not in model):
        return run_on_claude(agent, task, repeat, model, keep, work, seed, check, f"{title}\n\n{body}")

    omp = work / "bin/omp"
    omp.parent.mkdir()
    # code-agent sets its own session folder and spending limit.
    limits = {"persist": f"--session-dir '{work}/sessions'", "roboomp": f"--max-cost {RUN_USD}",
              "omp": f"--session-dir '{work}/sessions' --max-cost {RUN_USD}", "code-agent": ""}[agent]
    # roboomp gives omp an empty data folder. Undo that, so both agents use the same omp login.
    omp.write_text(f"#!/bin/sh\nunset XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME XDG_CONFIG_HOME\nexec '{shutil.which('omp')}' \"$@\" --thinking {THINKING} {limits}\n")
    omp.chmod(0o755)
    # Drop unrelated keys, so no agent can reach a service the other cannot.
    env = {k: v for k, v in os.environ.items() if not k.endswith(("_KEY", "_TOKEN", "_SECRET"))}
    env |= GIT_ENV | {"OMP_BIN": str(omp), "PYTHONDONTWRITEBYTECODE": "1",
                      "OPTCHAT_METRICS_FILE": str(work / "optchat-metrics.txt")}

    if agent == "persist":
        command = ["oc", "persist", "--print", "--budget", str(RUN_USD), "--minutes", str(RUN_MINUTES),
                   "--verify", check, "--model", model, f"{title}\n\n{body}"]
    elif agent == "omp":
        command = [str(omp), "--print", "--auto-approve", "--max-time", f"{RUN_MINUTES}m", "--model", model, f"{title}\n\n{body}"]
    elif agent == "code-agent":
        env |= code_agent_env(work)
        command = [*CODE_AGENT, "--engine", "omp", "--model", model, "--budget", str(RUN_USD), "--minutes", str(RUN_MINUTES),
                   "--dir", str(seed), "--check", check, f"{title}\n\n{body}"]
    else:
        git(work, "clone", "-q", "--bare", str(seed), str(work / "upstream.git"))
        (work / "job.json").write_text(json.dumps({"title": title, "body": body}))
        # The omp sandbox extension (tools/omp-extensions) lets shell commands write only inside the
        # checkout. roboomp keeps the Git data beside it, so allow that one folder too, or no commit works.
        pool = json.dumps({"filesystem": {"allowWrite": [".", "/tmp", str(work / "workspaces/_pool")]}})
        allow = (f"mkdir -p .omp && echo '{pool}' > .omp/sandbox.json && "
                 "echo .omp/sandbox.json >> \"$(git rev-parse --git-path info/exclude)\"")
        (work / "robomp.toml").write_text(
            '[[repos."bench/project".workspace.bootstrap]]\nname = "sandbox"\nbest_effort = false\n'
            f'command = {json.dumps(["bash", "-c", allow])}\n'
            '[[repos."bench/project".gates]]\nname = "tests"\n'
            f'command = {json.dumps(["bash", "-c", check])}\non = ["push", "open_pr"]\ntimeout = 120\n')
        env |= {"ROBOMP_CONFIG": str(work / "robomp.toml"), "ROBOMP_OMP_COMMAND": str(omp), "ROBOMP_MODEL": model,
                "ROBOMP_THINKING": THINKING, "ROBOMP_TASK_TIMEOUT_SECONDS": str(RUN_MINUTES * 60),
                "ROBOMP_BOT_LOGIN": "bench-bot", "ROBOMP_GIT_AUTHOR_EMAIL": "bench@example.invalid",
                "ROBOMP_REPO_ALLOWLIST": "bench/project", "ROBOMP_WORKSPACE_ROOT": str(work / "workspaces"),
                "ROBOMP_SQLITE_PATH": str(work / "robomp.sqlite"), "ROBOMP_LOG_DIR": str(work / "logs"),
                "GITHUB_WEBHOOK_SECRET": "unused", "GITHUB_TOKEN": "unused"}
        command = [str(ROBOOMP_PYTHON), str(HERE / "roboomp_task.py"), str(work)]

    started = time.monotonic()
    with (work / "agent.log").open("w") as log:
        process = subprocess.Popen(command, cwd=seed, env=env, stdin=subprocess.DEVNULL,
                                   stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            code = process.wait(timeout=RUN_MINUTES * 60 + 120)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, 9)
            code = process.wait()
    seconds = round(time.monotonic() - started, 1)

    record = {"agent": agent, "task": task, "repeat": repeat, "model": model, "exit": code, "seconds": seconds, **usage(work)}
    tree = seed
    if agent == "roboomp":
        # roboomp delivers a pull request, so score the branch it pushed.
        result = work / "roboomp.json"
        record["roboomp"] = json.loads(result.read_text()) if result.exists() else None
        pulls = (record["roboomp"] or {}).get("pulls")
        tree = work / "delivered"
        git(work, "clone", "-q", *(["-b", pulls[0]["head"]["ref"].split(":")[-1]] if pulls else []),
            str(work / "upstream.git"), str(tree))
    elif agent == "code-agent":
        tree = its_copy(work) or seed
    return finish(record, task, tree, work, keep)


def code_agent_env(work):
    return {"CHECKOUT_BIN": str(TOOLS / "checkout/checkout"), "CHECKOUTS_DIR": str(work / "copies"), "CHECKOUTS_STATE": str(work / "checkouts"),
            "CODE_INDEX_BIN": str(TOOLS / "code-index/code-index"), "CODE_INDEX_DB": str(work / "index.sqlite"), "AGENT_STATE": str(work / "state")}


def its_copy(work):
    """code-agent works in a private copy, and that is what gets scored."""
    copies = sorted((work / "copies").glob("*/.git"))
    return copies[0].parent if copies else None


def run_on_claude(agent, task, repeat, model, keep, work, seed, check, report):
    env = dict(os.environ) | {"PYTHONDONTWRITEBYTECODE": "1"}
    if agent == "code-agent":
        env |= code_agent_env(work)
        command = [*CODE_AGENT, "--model", model, "--budget", str(RUN_USD), "--minutes", str(RUN_MINUTES),
                   "--dir", str(seed), "--check", check, report]
        if LOCAL_URL:
            command[-1:-1] = ["--engine", "local", "--url", LOCAL_URL]
    else:
        program = os.environ.get("CLAUDE_BIN") or shutil.which("claude") or os.environ["CLAUDE_CODE_EXECPATH"]
        command = [program, "--print", "--output-format", "stream-json", "--verbose", "--model", model, "--max-budget-usd", str(RUN_USD),
                   "--setting-sources", "", "--strict-mcp-config", "--permission-mode", "acceptEdits", "--allowedTools",
                   "Read,Edit,Write,Grep,Glob,Bash(python3:*),Bash(node:*),Bash(grep:*),Bash(ls:*),Bash(cat:*),Bash(git diff:*)", "--", report]
    started = time.monotonic()
    log = work / ("agent.log" if agent == "code-agent" else "claude.jsonl")
    with log.open("w") as out:
        try:
            code = subprocess.run(command, cwd=seed, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT,
                                  timeout=RUN_MINUTES * 60 + 120).returncode
        except subprocess.TimeoutExpired:
            code = 124
    seconds = round(time.monotonic() - started, 1)
    if agent == "claude":
        shutil.copy(log, work / "agent.log")
    record = {"agent": agent, "task": task, "repeat": repeat, "model": model, "exit": code, "seconds": seconds, **claude_usage(work)}
    return finish(record, task, its_copy(work) or seed, work, keep)


def finish(record, task, tree, work, keep):
    git(tree, "add", "-A")
    base = git(tree, "rev-list", "--max-parents=0", "HEAD").strip()
    record["diff"] = git(tree, "diff", "--cached", base)
    record["passed"], record["test_output"] = score(task, tree)
    record["claimed_done"] = record["exit"] == 0
    # The answers are on this disk. A run that came across them does not count.
    record["saw_answers"] = any(str(TASKS) in path.read_text(errors="replace") for path in work.rglob("*.jsonl"))
    record["log_tail"] = (work / "agent.log").read_text(errors="replace")[-2500:]
    if keep:
        record["work"] = str(work)
    else:
        shutil.rmtree(work, ignore_errors=True)
    # Raw records are committed, so keep this machine's folder names out of them.
    if not keep:
        text = json.dumps(record).replace(str(work), "WORK").replace(str(HOME), "~")
        record = json.loads(text)
    return record


def report(folder):
    records = [json.loads(path.read_text()) for path in sorted(folder.glob("*-*.json"))]
    print("| Agent | Hidden tests passed | Said done but failed | Median time | Median cost | Total cost |")
    print("| --- | --- | --- | --- | --- | --- |")
    agents = [a for a in (*AGENTS, "claude") if any(r["agent"] == a for r in records)]
    for agent in agents:
        mine = [r for r in records if r["agent"] == agent]
        if mine:
            print(f"| {agent} | {sum(r['passed'] and not r['saw_answers'] for r in mine)}/{len(mine)} "
                  f"| {sum(r['claimed_done'] and not r['passed'] for r in mine)} "
                  f"| {statistics.median(r['seconds'] for r in mine):.0f} s "
                  f"| ${statistics.median(r['usd'] for r in mine):.4f} | ${sum(r['usd'] for r in mine):.4f} |")
    print("\n| Task | " + " | ".join(agents) + " |\n| --- |" + " --- |" * len(agents))
    for task in sorted({r["task"] for r in records}):
        cells = [[r for r in records if (r["agent"], r["task"]) == (agent, task)] for agent in agents]
        print(f"| {task} | " + " | ".join(f"{sum(r['passed'] for r in c)}/{len(c)}" for c in cells) + " |")


def main():
    global LOCAL_URL, RUN_MINUTES
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--report", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--tasks", default="")
    parser.add_argument("--agents", default="persist,roboomp")
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--total-usd", type=float, default=3.0)
    parser.add_argument("--model", default=DEFAULT_MODEL)
    parser.add_argument("--url", default="", help="an OpenAI-style server for code-agent, instead of your Claude login")
    parser.add_argument("--minutes", type=int, default=RUN_MINUTES, help="time limit of one run")
    parser.add_argument("--keep", action="store_true", help="keep each run's folder")
    args = parser.parse_args()
    LOCAL_URL, RUN_MINUTES = args.url, args.minutes
    if args.verify:
        return verify()
    if args.report:
        return report(args.report)
    if args.url and "code-agent" not in args.agents.split(","):
        parser.error("--url needs --agents code-agent")
    if not args.out:
        parser.error("--out is required")
    if verify():
        return 1
    args.out.mkdir(parents=True, exist_ok=True)
    spent = sum(json.loads(path.read_text())["usd"] for path in args.out.glob("*-*.json"))
    running, refused, lock = 0, None, threading.Lock()

    def job(agent, task, repeat):
        nonlocal spent, running, refused
        path = args.out / f"{task}-{repeat}-{agent}.json"
        if path.exists():
            return
        with lock:
            if refused:
                return
            # Every run still going may use its whole limit.
            if spent + (running + 1) * RUN_USD > args.total_usd:
                print(f"not started, total limit reached: {path.stem}", flush=True)
                return
            running += 1
        record = None
        try:
            record = run_one(agent, task, repeat, args.model, args.keep)
            if record["refused"]:
                refused = record["refused"]
                return
            path.write_text(json.dumps(record, indent=1) + "\n")
            print(f"{path.stem}: passed={record['passed']} exit={record['exit']} "
                  f"{record['seconds']} s ${record['usd']:.4f} {record['replies']} replies", flush=True)
        finally:
            with lock:
                running -= 1
                spent += record["usd"] if record else RUN_USD

    names = args.tasks.split(",") if args.tasks else task_names()
    order = [(agent, task, repeat) for repeat in range(1, args.repeats + 1) for task in names for agent in args.agents.split(",")]
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for future in [pool.submit(job, *item) for item in order]:
            future.result()
    print(f"spent ${spent:.4f}")
    if refused:
        print(f"stopped, the model provider refused the account: {refused}\nRun the same command again to continue.")
        return 1
    return report(args.out)


if __name__ == "__main__":
    sys.exit(main())
