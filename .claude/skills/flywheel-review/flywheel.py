#!/usr/bin/env python3
"""Gather br/bv flywheel evidence into an orientation briefing.

This is an evidence collector, not a summarizer. It answers "what does the
ledger actually say" so the agent reading its output can answer "what is this
project building, where does it stand, and where is it going" -- by then
reading the code it points at.

Read-only: every br/bv/git subcommand invoked here is a query. Nothing claims,
closes, commits, or mutates. Safe to run mid-swarm.

Usage:
    python3 flywheel.py                 # markdown briefing, last 10 closed beads
    python3 flywheel.py --last 20       # widen the "what just landed" window
    python3 flywheel.py --since 3d      # commit-correlation window (bv syntax)
    python3 flywheel.py --json          # machine-readable bundle
    python3 flywheel.py --dir /path/to/repo
    python3 flywheel.py --epic <id>     # reality-check evidence for one epic
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timedelta, timezone

TIMEOUT = 120
WARNINGS = []

# Paths that are ledger/process bookkeeping rather than product code. Beads
# churn these on every status change, so they drown out real source in any
# frequency ranking.
LEDGER_PREFIXES = (".beads/", ".recursive/", ".claude/", "tasks/")


# --------------------------------------------------------------------------
# process plumbing
# --------------------------------------------------------------------------

def run(cmd, cwd):
    """Run a command, return (ok, stdout, stderr). Never raises."""
    # br/bv tracing on stderr buries the real error; see Gotchas in SKILL.md.
    env = dict(os.environ, RUST_LOG="error")
    try:
        p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=TIMEOUT, env=env)
        return p.returncode == 0, p.stdout, p.stderr
    except FileNotFoundError:
        return False, "", "%s: not on PATH" % cmd[0]
    except subprocess.TimeoutExpired:
        return False, "", "timed out after %ss" % TIMEOUT


def run_json(cmd, cwd, unwrap=None, quiet=False):
    """Run a command expecting JSON on stdout.

    `unwrap` names a top-level key to descend into -- bv nests its real payload
    under 'triage' / 'plan' rather than returning it at the top level.
    Returns None on any failure so a partial ledger still yields a briefing.
    """
    ok, out, err = run(cmd, cwd)
    if not ok or not out.strip():
        if not quiet:
            detail = (err or "no output").strip().splitlines()
            try:  # `br ... --json` reports errors as JSON on stdout
                detail = [json.loads(out)["error"]["message"]]
            except (ValueError, KeyError, TypeError):
                pass
            WARNINGS.append("%s -> %s" % (" ".join(cmd), detail[0][:160] if detail else "no output"))
        return None
    try:
        data = json.loads(out)
    except json.JSONDecodeError as exc:
        if not quiet:
            WARNINGS.append("%s -> unparseable JSON (%s)" % (" ".join(cmd), exc))
        return None
    if unwrap and isinstance(data, dict):
        return data.get(unwrap)
    return data


def issues_of(payload):
    """br is inconsistent about envelopes.

    `br list --format json` returns {"issues": [...], "total": n, ...} while
    `br ready --json`, `br blocked --json`, `br epic status --json` and
    `br comments --json` return a bare list. Normalize both to a list.
    """
    if payload is None:
        return []
    if isinstance(payload, dict):
        return payload.get("issues") or []
    if isinstance(payload, list):
        return payload
    return []


# --------------------------------------------------------------------------
# workspace + time helpers
# --------------------------------------------------------------------------

def resolve_workspace(start):
    d = os.path.abspath(start)
    while True:
        if os.path.isdir(os.path.join(d, ".beads")):
            return d
        parent = os.path.dirname(d)
        if parent == d:
            return None
        d = parent


# br emits mixed timestamp precision: microseconds in some records, nanoseconds
# in others (notably ledgers imported from JSONL). datetime.fromisoformat accepts
# only 3 or 6 fractional digits before Python 3.11, so normalize to 6.
FRAC_RE = re.compile(r"\.(\d+)")


def parse_ts(value):
    if not value:
        return None
    v = value.replace("Z", "+00:00")
    v = FRAC_RE.sub(lambda m: "." + m.group(1)[:6].ljust(6, "0"), v, count=1)
    try:
        dt = datetime.fromisoformat(v)
    except ValueError:
        return None
    return dt.replace(tzinfo=timezone.utc) if dt.tzinfo is None else dt


def ago(value, now):
    dt = parse_ts(value)
    if not dt:
        return "?"
    secs = (now - dt).total_seconds()
    if secs < 3600:
        return "%dm ago" % (secs // 60)
    if secs < 86400:
        return "%dh ago" % (secs // 3600)
    return "%dd ago" % (secs // 86400)


def parse_since(spec):
    """bv-style relative window ('7d', '2w', '1m') -> timedelta."""
    spec = (spec or "7d").strip()
    try:
        n = int(spec[:-1])
    except (ValueError, IndexError):
        return timedelta(days=7)
    return {"d": timedelta(days=n), "w": timedelta(weeks=n),
            "m": timedelta(days=30 * n)}.get(spec[-1], timedelta(days=7))


def trunc(text, n):
    text = " ".join((text or "").split())
    return text if len(text) <= n else text[: n - 1] + "…"


def is_ledger_path(path):
    return path.startswith(LEDGER_PREFIXES)


# --------------------------------------------------------------------------
# code-reference mining
# --------------------------------------------------------------------------

# Bead notes and comments cite source locations inline ("bead_outbox.rs:78",
# "crates/company-os-core/src/task_admission.rs"). Those citations are a far
# better pointer to the relevant code than commit correlation, because the
# ledger runs ahead of git in an agent swarm.
PATH_RE = re.compile(
    r"(?<![\w/.-])((?:[\w.-]+/)+[\w.-]+\.[A-Za-z][\w]{0,4})(?::(\d+))?"
)


def mine_paths(text, root, seen):
    """Extract file references from prose, keeping only paths that exist."""
    found = []
    for match in PATH_RE.finditer(text or ""):
        path, line = match.group(1), match.group(2)
        if is_ledger_path(path) or path in seen:
            continue
        if not os.path.exists(os.path.join(root, path)):
            continue
        seen.add(path)
        found.append(path + (":" + line if line else ""))
    return found


# --------------------------------------------------------------------------
# collection
# --------------------------------------------------------------------------

def collect(root, last, since, fanout_max):
    now = datetime.now(timezone.utc)
    cutoff = now - parse_since(since)
    has_bv = shutil.which("bv") is not None

    data = {
        "workspace": root,
        "generated_at": now.isoformat(),
        "window": {"closed_beads": last, "commit_since": since, "fanout_max": fanout_max},
    }

    # --- ledger state -----------------------------------------------------
    data["stats"] = run_json(["br", "stats", "--json"], root) or {}

    closed = issues_of(run_json(["br", "list", "--status", "closed", "--format", "json"], root))
    # br's --sort/--reverse does not order closed issues by closed_at, so sort here.
    closed.sort(key=lambda i: i.get("closed_at") or "", reverse=True)
    data["closed_recent"] = closed[:last]
    data["closed_in_window"] = len([i for i in closed if (parse_ts(i.get("closed_at")) or now) >= cutoff])

    in_prog = issues_of(run_json(["br", "list", "--status", "in_progress", "--format", "json"], root))
    in_prog.sort(key=lambda i: i.get("updated_at") or "", reverse=True)
    data["in_progress"] = in_prog

    data["ready"] = issues_of(run_json(["br", "ready", "--json"], root))
    data["blocked"] = issues_of(run_json(["br", "blocked", "--json"], root))
    data["epics"] = issues_of(run_json(["br", "epic", "status", "--json"], root))
    data["coordination"] = run_json(["br", "coordination", "status", "--json"], root) or {}

    # Closing rationale usually lives in the last comment, not close_reason --
    # close_reason is frequently just "see closing comment".
    data["closing_comments"] = {}
    for bead in data["closed_recent"]:
        bid = bead.get("id")
        comments = issues_of(run_json(["br", "comments", bid, "--json"], root, quiet=True))
        if comments:
            data["closing_comments"][bid] = comments[-1]

    # --- graph analysis (bv) ---------------------------------------------
    if has_bv:
        data["triage"] = run_json(["bv", "--robot-triage"], root, unwrap="triage") or {}
        # Ask for many: markdown and ledger files dominate the raw ranking, so
        # the source-only view is a thin slice of whatever bv returns.
        data["hotspots"] = run_json(["bv", "--robot-file-hotspots", "--hotspots-limit", "80"], root) or {}
        hist = run_json(["bv", "--robot-history", "--history-since", since], root) or {}
    else:
        WARNINGS.append("bv not on PATH -- velocity, graph health and commit correlation omitted")
        data["triage"] = data["hotspots"] = {}
        hist = {}
    data["history_stats"] = hist.get("stats") or {}

    # bv returns a history entry for EVERY bead regardless of --history-since;
    # the window filters the commit range, not the bead set. Keep only beads
    # with events in range.
    histories = {b: h for b, h in (hist.get("histories") or {}).items() if (h or {}).get("events")}
    data["bead_commits"], data["broadcast_commits"] = attribute_commits(root, histories, fanout_max)

    # --- code surface -----------------------------------------------------
    data["worktree"] = worktree_state(root)
    data["cited_paths"] = cite_paths(root, data)
    return data


def attribute_commits(root, histories, fanout_max):
    """Map bead -> commits/files, discarding broadcast commits.

    bv's co_committed correlation links a bead to any commit that touched its
    line in .beads/issues.jsonl. A single ledger-sync commit therefore claims
    every bead whose status moved that day. Any commit fanning out to more
    than `fanout_max` beads is treated as bookkeeping, not that bead's code.
    """
    fanout = {}
    for bid, hist in histories.items():
        for ev in hist.get("events") or []:
            sha = ev.get("commit_sha")
            if sha:
                fanout.setdefault(sha, set()).add(bid)

    file_cache = {}

    def files_for(sha):
        if sha not in file_cache:
            ok, out, _ = run(["git", "show", "--pretty=format:", "--name-only", sha], root)
            file_cache[sha] = [l.strip() for l in out.splitlines() if l.strip()] if ok else []
        return file_cache[sha]

    broadcast = []
    for sha, beads in sorted(fanout.items(), key=lambda kv: -len(kv[1])):
        if len(beads) > fanout_max:
            ok, subject, _ = run(["git", "log", "-1", "--pretty=%s", sha], root)
            broadcast.append({
                "sha": sha[:8],
                "bead_count": len(beads),
                "subject": subject.strip() if ok else "",
                "files": files_for(sha)[:6],
            })

    per_bead = {}
    for bid, hist in histories.items():
        shas, files = [], []
        for ev in hist.get("events") or []:
            sha = ev.get("commit_sha")
            if not sha or sha in shas or len(fanout.get(sha, ())) > fanout_max:
                continue
            shas.append(sha)
            for f in files_for(sha):
                if f not in files and not is_ledger_path(f):
                    files.append(f)
        if shas:
            per_bead[bid] = {"commits": shas, "files": files}
    return per_bead, broadcast


def worktree_state(root):
    """Uncommitted changes.

    In an agent swarm the ledger runs well ahead of git, so the working tree is
    often where the current work actually lives.
    """
    ok, out, _ = run(["git", "status", "--porcelain"], root)
    if not ok:
        return {}
    entries = []
    for line in out.splitlines():
        if len(line) > 3:
            entries.append({"state": line[:2].strip(), "path": line[3:].strip()})
    source = [e for e in entries if not is_ledger_path(e["path"])]
    by_area = {}
    for e in source:
        parts = e["path"].split("/")
        area = "/".join(parts[:2]) if len(parts) > 2 else parts[0]
        by_area[area] = by_area.get(area, 0) + 1
    ok, out, _ = run(["git", "log", "-1", "--pretty=%h %s (%cr)"], root)
    return {
        "total_changed": len(entries),
        "source_changed": len(source),
        "by_area": sorted(by_area.items(), key=lambda kv: -kv[1]),
        "head": out.strip() if ok else "",
    }


def cite_paths(root, data):
    """Source locations cited in the prose of recent and in-flight beads."""
    out = {}
    seen = set()
    targets = [(b, "closed") for b in data["closed_recent"]]
    targets += [(b, "in flight") for b in data["in_progress"][:10]]
    for bead, kind in targets:
        bid = bead.get("id")
        text = " ".join(filter(None, [
            bead.get("notes"),
            (data["closing_comments"].get(bid) or {}).get("text"),
        ]))
        for claim in (data.get("coordination") or {}).get("claims") or []:
            if (claim.get("issue") or {}).get("id") == bid:
                for c in (claim["issue"].get("latest_comments") or [])[:2]:
                    text += " " + (c.get("text") or "")
        paths = mine_paths(text, root, seen)
        if paths:
            out[bid] = {"kind": kind, "paths": paths}
    return out


# --------------------------------------------------------------------------
# rendering
# --------------------------------------------------------------------------

def render(d):
    now = parse_ts(d["generated_at"])
    L = []
    add = L.append

    add("# Flywheel orientation briefing")
    add("")
    add("Workspace: `%s`" % d["workspace"])
    add("Generated %s · window: last %d closed beads, commits since %s"
        % (d["generated_at"], d["window"]["closed_beads"], d["window"]["commit_since"]))
    add("")
    add("> This is ledger evidence, not a conclusion. Sections 2-4 are what the beads")
    add("> *claim*; section 5 is the code to read before you believe them.")
    add("")

    # ---- 1 ---------------------------------------------------------------
    add("## 1. Where it stands")
    add("")
    summary = (d.get("stats") or {}).get("summary") or {}
    if summary:
        add("| open | in progress | blocked | ready | closed | avg lead time |")
        add("|---|---|---|---|---|---|")
        add("| %s | %s | %s | %s | %s | %.1f h |" % (
            summary.get("open_issues", "?"), summary.get("in_progress_issues", "?"),
            summary.get("blocked_issues", "?"), summary.get("ready_issues", "?"),
            summary.get("closed_issues", "?"), summary.get("average_lead_time_hours") or 0.0))
        add("")

    recent = (d.get("stats") or {}).get("recent_activity") or {}
    if recent:
        add("Last %sh: **%s created**, **%s closed**, %s updated, %s commits."
            % (recent.get("hours_tracked", 24), recent.get("issues_created", 0),
               recent.get("issues_closed", 0), recent.get("issues_updated", 0),
               recent.get("commit_count", 0)))
        add("")

    health = (d.get("triage") or {}).get("project_health") or {}
    velocity = health.get("velocity") or {}
    if velocity:
        add("Velocity: **%s closed in 7d**, %s in 30d, avg %.1f days to close."
            % (velocity.get("closed_last_7_days", 0), velocity.get("closed_last_30_days", 0),
               velocity.get("avg_days_to_close") or 0.0))
        weekly = [w for w in (velocity.get("weekly") or []) if w.get("closed")]
        if weekly:
            add("Weekly closes (newest first): %s"
                % " → ".join("%s:%s" % (w["week_start"][:10], w["closed"]) for w in weekly[:6]))
        add("")

    graph = health.get("graph") or {}
    if graph:
        add("Dependency graph: %s nodes / %s edges, cycles: **%s**."
            % (graph.get("node_count", "?"), graph.get("edge_count", "?"),
               "YES — unhealthy" if graph.get("has_cycles") else "none"))
        add("")

    coord = (d.get("coordination") or {}).get("summary") or {}
    if coord:
        flags = [("%s %s" % (coord[k], label)) for k, label in (
            ("stale_candidate", "stale"), ("abandoned_likely", "likely abandoned"),
            ("blocked_by_active_reservation", "blocked by reservation"),
            ("ambiguous", "ambiguous")) if coord.get(k)]
        add("Claims: %s total, %s unassigned, %s fresh.%s"
            % (coord.get("total_claims", "?"), coord.get("unassigned", "?"),
               coord.get("fresh", "?"), ("  ⚠️ " + ", ".join(flags)) if flags else ""))
        add("")

    wt = d.get("worktree") or {}
    if wt.get("total_changed"):
        add("Working tree: **%s file%s changed, %s of them source** — uncommitted."
            % (wt["total_changed"], "" if wt["total_changed"] == 1 else "s", wt["source_changed"]))
        if wt.get("head"):
            add("HEAD: `%s`" % wt["head"])
        add("")

    # ---- 2 ---------------------------------------------------------------
    closed_recent = d.get("closed_recent") or []
    add("## 2. What just landed (last %d closed)" % len(closed_recent))
    add("")
    add("The most recent decisions the project made, newest first.")
    add("")
    for bead in closed_recent:
        bid = bead.get("id", "?")
        add("### `%s` — %s" % (bid, bead.get("title", "")))
        meta = ["closed %s" % ago(bead.get("closed_at"), now),
                "P%s" % bead.get("priority", "?"), bead.get("issue_type", "?")]
        if bead.get("labels"):
            meta.append(", ".join(bead["labels"][:5]))
        add("*%s*" % " · ".join(meta))
        add("")
        if bead.get("close_reason"):
            add("**Closed because:** %s" % trunc(bead["close_reason"], 400))
            add("")
        comment = (d.get("closing_comments") or {}).get(bid)
        if comment:
            add("**Closing comment** (%s, %s): %s"
                % (comment.get("author", "?"), ago(comment.get("created_at"), now),
                   trunc(comment.get("text"), 900)))
            add("")
        touched = (d.get("bead_commits") or {}).get(bid)
        if touched and touched.get("files"):
            add("**Commits:** %s → %s"
                % (", ".join("`%s`" % s[:8] for s in touched["commits"]),
                   ", ".join("`%s`" % f for f in touched["files"][:10])))
            add("")
        add("Full detail: `br show %s`" % bid)
        add("")

    # ---- 3 ---------------------------------------------------------------
    in_prog = d.get("in_progress") or []
    add("## 3. In flight right now (%d claimed)" % len(in_prog))
    add("")
    add("Latest note per claim — this is where the swarm's live reasoning is.")
    add("")
    claims = {(c.get("issue") or {}).get("id"): c
              for c in (d.get("coordination") or {}).get("claims") or []}
    for bead in in_prog[:15]:
        bid = bead.get("id", "?")
        add("- **`%s`** P%s — %s  *(updated %s)*"
            % (bid, bead.get("priority", "?"), trunc(bead.get("title"), 90),
               ago(bead.get("updated_at"), now)))
        comments = ((claims.get(bid) or {}).get("issue") or {}).get("latest_comments") or []
        if comments:
            add("  - %s" % trunc(comments[0].get("text"), 300))
    if len(in_prog) > 15:
        add("- … and %d more (`br list --status in_progress`)" % (len(in_prog) - 15))
    add("")

    # ---- 4 ---------------------------------------------------------------
    add("## 4. Where this is going")
    add("")
    epics = d.get("epics") or []
    if epics:
        add("### Programs (epics) — the stated destination")
        add("")
        for e in epics:
            ep = e.get("epic") or {}
            add("- **`%s`** — %s  [%s/%s children closed%s]"
                % (ep.get("id", "?"), ep.get("title", ""), e.get("closed_children", 0),
                   e.get("total_children", 0),
                   ", eligible to close" if e.get("eligible_for_close") else ""))
            if ep.get("description"):
                add("  - %s" % trunc(ep["description"], 500))
        add("")

    picks = ((d.get("triage") or {}).get("quick_ref") or {}).get("top_picks") or []
    if picks:
        add("### Highest graph impact")
        add("")
        for p in picks[:5]:
            add("- **`%s`** — %s (unblocks %s)"
                % (p.get("id"), trunc(p.get("title"), 80), p.get("unblocks", 0)))
            for r in (p.get("reasons") or [])[:3]:
                add("  - %s" % r)
        add("")

    ready = d.get("ready") or []
    if ready:
        add("### Ready to claim (%d)" % len(ready))
        add("")
        for r in sorted(ready, key=lambda x: x.get("priority", 9))[:10]:
            add("- `%s` P%s — %s" % (r.get("id"), r.get("priority", "?"), trunc(r.get("title"), 85)))
        add("")

    blocked = d.get("blocked") or []
    if blocked:
        add("### Blocked (%d) — what the flywheel is waiting on" % len(blocked))
        add("")
        for b in sorted(blocked, key=lambda x: x.get("priority", 9))[:10]:
            add("- `%s` P%s — %s" % (b.get("id"), b.get("priority", "?"), trunc(b.get("title"), 80)))
            deps = b.get("blocked_by") or []
            if deps:
                add("  - waiting on: %s" % ", ".join("`%s`" % x for x in deps[:4]))
        add("")

    # ---- 5 ---------------------------------------------------------------
    add("## 5. Code to read before you conclude anything")
    add("")

    cited = d.get("cited_paths") or {}
    if cited:
        add("### Source cited by the beads themselves")
        add("")
        add("Paths named in bead notes and comments, filtered to files that exist.")
        add("This is the highest-signal pointer to the relevant code.")
        add("")
        for bid, info in list(cited.items())[:14]:
            add("- `%s` (%s): %s"
                % (bid, info["kind"], ", ".join("`%s`" % p for p in info["paths"][:8])))
        add("")

    wt = d.get("worktree") or {}
    if wt.get("by_area"):
        add("### Uncommitted work by area")
        add("")
        add("%s source files are modified but not committed. In a running swarm this"
            % wt["source_changed"])
        add("is usually the current state of the work, ahead of anything in git log.")
        add("")
        for area, count in wt["by_area"][:15]:
            add("- `%s` — %s file%s" % (area, count, "" if count == 1 else "s"))
        add("")

    hotspots = (d.get("hotspots") or {}).get("hotspots") or []
    source_hot = [h for h in hotspots if not is_ledger_path(h.get("file_path", ""))
                  and not h.get("file_path", "").endswith(".md")]
    if source_hot:
        add("### Source hotspots (most beads per file)")
        add("")
        add("| file | beads | open | closed |")
        add("|---|---|---|---|")
        for h in source_hot[:12]:
            add("| `%s` | %s | %s | %s |" % (h.get("file_path"), h.get("total_beads"),
                                             h.get("open_beads"), h.get("closed_beads")))
        add("")

    broadcast = d.get("broadcast_commits") or []
    if broadcast:
        add("### Ignored: broadcast commits")
        add("")
        add("These commits correlate to more than %d beads each, which means bv matched"
            % d["window"]["fanout_max"])
        add("them through `.beads/issues.jsonl` churn, not real code authorship. They are")
        add("excluded from the per-bead attribution above.")
        add("")
        for b in broadcast[:6]:
            add("- `%s` — %s beads — %s" % (b["sha"], b["bead_count"], trunc(b["subject"], 70)))
        add("")

    hs = d.get("history_stats") or {}
    if hs:
        add("Commit correlation in window: %s beads linked to %s commits (avg cycle %.1f days)."
            % (hs.get("beads_with_commits", 0), hs.get("total_commits", 0),
               hs.get("avg_cycle_time_days") or 0.0))
        add("")

    if WARNINGS:
        add("## Collection warnings")
        add("")
        for w in WARNINGS:
            add("- %s" % w)
        add("")

    return "\n".join(L)


# --------------------------------------------------------------------------
# reality check: does closing every open child meet the epic's goal?
# --------------------------------------------------------------------------

LIST_ITEM_RE = re.compile(r"^\s*(?:[-*+]|\d+[.)])\s+(.*\S)")
AC_HEADING_RE = re.compile(r"^#+\s*acceptance criteria\s*$", re.I | re.M)
PLAN_RE = re.compile(r"(?:Plan:\s*`?)?\b(docs/plans/[\w./-]+\.md)")


def acceptance_text(issue):
    """The epic's acceptance criteria, from the field or a description section.

    Some epics carry their criteria under an '## Acceptance Criteria' heading in
    the description instead of the dedicated field, sometimes with the newlines
    stored as literal '\\n'.
    """
    text = (issue.get("acceptance_criteria") or "").strip()
    if text:
        return text
    desc = (issue.get("description") or "").replace("\\n", "\n")
    match = AC_HEADING_RE.search(desc)
    if not match:
        return ""
    rest = desc[match.end():]
    nxt = re.search(r"^#+\s", rest, re.M)
    return (rest[: nxt.start()] if nxt else rest).strip()


def split_criteria(text):
    """Split acceptance text into individually checkable criteria.

    List items when the text is a list; otherwise clauses split on ';' and on
    sentence ends. Over-splitting is cheaper than under-splitting here: the
    reader merges two clauses easily but misses a criterion hidden in a long one.
    """
    text = (text or "").replace("\\n", "\n").strip()
    if not text:
        return []
    items = [m.group(1) for m in map(LIST_ITEM_RE.match, text.splitlines()) if m]
    if items:
        return items
    flat = " ".join(text.split())
    parts = re.split(r";\s+|(?<=[.!?])\s+(?=[A-Z`])", flat)
    return [p.strip().rstrip(";") for p in parts if p.strip(" .;")]


def epic_descendants(epic_id, lookup):
    """Children through parent-child `dependents` edges, depth-first.

    `lookup(id)` returns the `br show <id> --json` issue. `br list` rows carry
    only dependency counts, not edges, so the walk goes through `br show`.
    """
    def child_ids(issue):
        return [d.get("id") for d in (issue or {}).get("dependents") or []
                if d.get("dependency_type") == "parent-child"]

    seen, out, stack = {epic_id}, [], child_ids(lookup(epic_id))
    while stack:
        cid = stack.pop()
        if cid in seen:
            continue
        seen.add(cid)
        issue = lookup(cid)
        if issue is None:
            WARNINGS.append("br show %s -> could not load child" % cid)
            continue
        if issue.get("status") != "tombstone":
            out.append(issue)
        stack.extend(child_ids(issue))
    return sorted(out, key=lambda i: [int(p) if p.isdigit() else p for p in re.split(r"(\d+)", i["id"])])


def collect_epic(root, epic_id):
    cache = {}

    def lookup(issue_id):
        if issue_id not in cache:
            shown = run_json(["br", "show", issue_id, "--json"], root)
            rows = issues_of(shown)
            cache[issue_id] = rows[0] if rows else None
        return cache[issue_id]

    epic = lookup(epic_id)
    if not epic:
        return None
    children = []
    for child in epic_descendants(epic_id, lookup):
        comments = child.get("comments") or []
        last = comments[-1] if comments else None
        children.append({
            "id": child["id"],
            "title": child.get("title"),
            "status": child.get("status"),
            "priority": child.get("priority"),
            "issue_type": child.get("issue_type"),
            "acceptance_criteria": trunc(acceptance_text(child), 400),
            "close_reason": child.get("close_reason"),
            "last_comment": trunc(last.get("text") if last else "", 500),
            "last_comment_at": last.get("created_at") if last else None,
        })
    blob = "\n".join([epic.get("description") or "", epic.get("acceptance_criteria") or ""])
    plans = sorted({m.group(1) for m in PLAN_RE.finditer(blob)})
    goal = (epic.get("description") or "").replace("\\n", "\n").strip()
    ac_in_goal = AC_HEADING_RE.search(goal)
    if ac_in_goal:  # criteria are listed separately; don't print them twice
        goal = goal[: ac_in_goal.start()].strip()
    open_children = [c for c in children if c["status"] != "closed"]
    return {
        "epic": {
            "id": epic["id"],
            "title": epic.get("title"),
            "status": epic.get("status"),
            "goal": goal,
        },
        "criteria": ["C%d: %s" % (n, c) for n, c in enumerate(split_criteria(acceptance_text(epic)), 1)],
        "plans": [{"path": p, "exists": os.path.exists(os.path.join(root, p))} for p in plans],
        "counts": {"children": len(children), "open": len(open_children),
                   "closed": len(children) - len(open_children)},
        "children": children,
    }


def render_epic(d):
    e = d["epic"]
    L = ["# Reality check: %s" % e["id"], "", "**%s** (%s)" % (e["title"], e["status"]), ""]
    L += ["## Goal", "", e["goal"] or "_(no description)_", ""]
    L += ["## Acceptance criteria", ""]
    L += ["- %s" % c for c in d["criteria"]] or ["_(none stated: the verdict cannot be checked against criteria; say so)_"]
    L += [""]
    if d["plans"]:
        L += ["## Plan", ""]
        L += ["- `%s`%s" % (p["path"], "" if p["exists"] else " (missing on disk)") for p in d["plans"]]
        L += [""]
    c = d["counts"]
    L += ["## Children (%d: %d open, %d closed)" % (c["children"], c["open"], c["closed"]), ""]
    for status_group, rows in (("Open", [x for x in d["children"] if x["status"] != "closed"]),
                               ("Closed", [x for x in d["children"] if x["status"] == "closed"])):
        if not rows:
            continue
        L += ["### %s" % status_group, ""]
        for x in rows:
            L.append("- `%s` [%s, P%s] %s" % (x["id"], x["status"], x["priority"], x["title"]))
            if x["acceptance_criteria"]:
                L.append("  - AC: %s" % x["acceptance_criteria"])
            if x["close_reason"]:
                L.append("  - closed: %s" % trunc(x["close_reason"], 200))
            if x["last_comment"]:
                L.append("  - last note (%s): %s" % ((x["last_comment_at"] or "?")[:10], x["last_comment"]))
        L.append("")
    if d.get("warnings"):
        L += ["## Collection warnings", ""] + ["- %s" % w for w in d["warnings"]] + [""]
    return "\n".join(L)


# --------------------------------------------------------------------------

def main():
    ap = argparse.ArgumentParser(description="br/bv flywheel orientation briefing")
    ap.add_argument("--dir", default=os.getcwd(), help="repo to inspect (default: cwd)")
    ap.add_argument("--last", type=int, default=10, help="how many recently closed beads to detail")
    ap.add_argument("--since", default="7d", help="commit window, bv syntax: 7d, 2w, 1m")
    ap.add_argument("--fanout-max", type=int, default=3,
                    help="a commit linked to more beads than this is treated as ledger churn")
    ap.add_argument("--json", action="store_true", help="emit the raw evidence bundle")
    ap.add_argument("--epic", metavar="ID",
                    help="reality-check evidence for one epic: goal, criteria, every child")
    args = ap.parse_args()

    root = resolve_workspace(args.dir)
    if not root:
        sys.stderr.write(
            "No .beads workspace found at or above %s\n"
            "This skill reads an existing beads ledger; run 'br init' first if this repo needs one.\n"
            % os.path.abspath(args.dir))
        return 2
    if not shutil.which("br"):
        sys.stderr.write("br is not on PATH (expected ~/.local/bin/br)\n")
        return 2

    if args.epic:
        data = collect_epic(root, args.epic)
        if data is None:
            sys.stderr.write("epic %s not found: %s\n" % (args.epic, "; ".join(WARNINGS) or "br show failed"))
            return 2
        data["warnings"] = WARNINGS
        print(json.dumps(data, indent=2) if args.json else render_epic(data))
        return 0

    data = collect(root, args.last, args.since, args.fanout_max)
    data["warnings"] = WARNINGS
    print(json.dumps(data, indent=2) if args.json else render(data))
    return 0


if __name__ == "__main__":
    sys.exit(main())
