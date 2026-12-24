"""Run one issue through roboomp's own triage job against an in-memory GitHub.

Usage: roboomp_task.py WORKDIR   (WORKDIR/job.json, upstream.git and robomp.toml exist)

Uses roboomp's real worker, prompts, tools and gates. Only the GitHub API is
simulated, so no bot account is needed. Every API call without a simulated answer
is recorded, because it could put roboomp at a disadvantage.
"""

import asyncio
import json
import logging
import sys
from pathlib import Path

import httpx
from robomp.config import load_settings
from robomp.db import Database
from robomp.github_client import GitHubClient
from robomp.sandbox import LocalGitTransport, SandboxManager
from robomp.tasks import triage_issue

REPO = "bench/project"


def forge(work, job, log):
    repo = {"id": 1, "full_name": REPO, "default_branch": "main", "clone_url": str(work / "upstream.git"),
            "private": False}
    issue = {"id": 1, "number": 1, "title": job["title"], "body": job["body"], "state": "open",
             "user": {"login": "reporter"}, "labels": [], "assignees": [], "html_url": "https://example.invalid/1"}
    root = f"/repos/{REPO}"

    def answer(request):
        method, path = request.method, request.url.path
        body = json.loads(request.content) if request.content else {}
        if method == "GET":
            if path == root:
                return 200, repo
            if path == f"{root}/issues/1":
                return 200, issue
            if path == f"{root}/issues/1/comments":
                return 200, log["comments"]
            if path == f"{root}/labels":
                return 200, log["labels"]
            if path in (f"{root}/issues/1/timeline", f"{root}/pulls", f"{root}/issues"):
                return 200, []
            if path.startswith("/search/"):
                return 200, {"total_count": 0, "incomplete_results": False, "items": []}
            if path == f"{root}/contents/.omp/robo":
                return 404, {"message": "Not Found"}
        if method == "POST":
            if path == f"{root}/issues/1/comments":
                comment = {"id": 100 + len(log["comments"]), "user": {"login": "bench-bot"}, "body": body["body"],
                           "created_at": "2026-12-22T00:00:00Z"}
                log["comments"].append(comment)
                return 201, comment
            if path == f"{root}/labels":
                log["labels"].append({"id": len(log["labels"]) + 1, **body})
                return 201, log["labels"][-1]
            if path == f"{root}/issues/1/labels":
                issue["labels"] += [{"name": name} for name in body["labels"]]
                return 200, issue["labels"]
            if path == f"{root}/pulls":
                pull = {"id": 7, "number": 7, "html_url": "https://example.invalid/7", "state": "open",
                        "head": {"ref": body["head"]}, "base": {"ref": body["base"]},
                        "title": body["title"], "body": body["body"]}
                log["pulls"].append(pull)
                return 201, pull
        log["unanswered"].append(f"{method} {path}")
        return 404, {"message": "Not Found"}

    def handler(request):
        status, payload = answer(request)
        return httpx.Response(status, json=payload)

    return httpx.MockTransport(handler), {"action": "opened", "issue": issue, "repository": repo}


async def main(work):
    job = json.loads((work / "job.json").read_text())
    log = {"comments": [], "labels": [], "pulls": [], "unanswered": [], "error": None}
    transport, payload = forge(work, job, log)
    settings = load_settings()
    settings.ensure_paths()
    db = Database(settings.sqlite_path)
    try:
        await triage_issue(settings=settings, db=db, github=GitHubClient("unused", transport=transport),
                           git_transport=LocalGitTransport(token=None), payload=payload, delivery_id="bench",
                           sandbox=SandboxManager(settings.workspace_root, profile_resolver=settings.for_repo))
    except Exception as error:  # recorded as the run's outcome
        log["error"] = f"{type(error).__name__}: {error}"
        logging.exception("roboomp stopped")
    row = db.get_issue(f"{REPO}#1")
    log["state"] = row.state if row else None
    db.close()
    (work / "roboomp.json").write_text(json.dumps(log, indent=1))
    return 0 if log["pulls"] else 1


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO)
    sys.exit(asyncio.run(main(Path(sys.argv[1]))))
