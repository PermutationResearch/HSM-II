#!/usr/bin/env python3
"""Swarm coordination brief for a beads (br/bv) workspace.

Answers, in one pass, the four questions an agent has when it joins or
resumes work in a shared ledger:

  1. What are the other agents holding right now, and is any of it stale?
  2. What landed recently (and with what proof)?
  3. What is blocked, and on what?
  4. What should I pick up next, and why that instead of something else?

Stdlib only. Talks to `br` (and optionally `bv`) via subprocess.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone

# ---------------------------------------------------------------- plumbing

BR = os.environ.get("BR_BIN", "br")
BV = os.environ.get("BV_BIN", "bv")


class BrError(RuntimeError):
    pass


def br_error_message(raw):
    """br writes a pretty-printed {"error":{...}} object to stderr on failure,
    so the first line is just "{" - dig the message out."""
    raw = (raw or "").strip()
    if not raw:
        return "no output"
    try:
        e = json.loads(raw).get("error") or {}
        parts = [e.get("code"), e.get("message"), e.get("hint")]
        return " | ".join(p for p in parts if p) or raw[:200]
    except (json.JSONDecodeError, AttributeError):
        return raw.splitlines()[0][:200]


def run_json(binary, args, timeout=120):
    """Run a br/bv subcommand and parse its stdout as JSON.

    RUST_LOG=error is forced: br's dependencies log to stderr at info level
    and drown the useful diagnostics otherwise.
    """
    env = dict(os.environ, RUST_LOG=os.environ.get("RUST_LOG", "error"), NO_COLOR="1")
    try:
        p = subprocess.run(
            [binary] + args,
            capture_output=True, text=True, timeout=timeout, env=env,
        )
    except FileNotFoundError:
        raise BrError("%s not found on PATH (set BR_BIN/BV_BIN)" % binary)
    except subprocess.TimeoutExpired:
        raise BrError("%s %s timed out after %ss" % (binary, " ".join(args), timeout))
    if p.returncode != 0:
        raise BrError("%s %s exited %d: %s" % (
            binary, " ".join(args), p.returncode,
            br_error_message(p.stderr or p.stdout)))
    out = p.stdout.strip()
    if not out:
        raise BrError("%s %s produced no output" % (binary, " ".join(args)))
    try:
        return json.loads(out)
    except json.JSONDecodeError as e:
        raise BrError("%s %s emitted non-JSON: %s" % (binary, " ".join(args), str(e)[:120]))


def issues_of(payload):
    """br is not consistent about envelopes: `ready`/`blocked` return a bare
    array, `list` returns {"issues": [...]}. Normalize both."""
    if isinstance(payload, list):
        return payload
    if isinstance(payload, dict):
        for key in ("issues", "data", "results"):
            if isinstance(payload.get(key), list):
                return payload[key]
    return []


NOW = datetime.now(timezone.utc)


def parse_ts(s):
    """br timestamps are RFC3339 with a Z and 6-digit fractions.
    datetime.fromisoformat can't take the Z before 3.11, so strip it."""
    if not s:
        return None
    s = s.strip()
    m = re.match(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(\.\d+)?(Z|[+-]\d{2}:?\d{2})?$", s)
    if not m:
        return None
    base, frac, tz = m.group(1), (m.group(2) or "")[:7], m.group(3)
    try:
        dt = datetime.strptime(base + frac, "%Y-%m-%dT%H:%M:%S.%f" if frac
                               else "%Y-%m-%dT%H:%M:%S")
    except ValueError:
        return None
    return dt.replace(tzinfo=timezone.utc)


def age(ts):
    dt = parse_ts(ts) if isinstance(ts, str) else ts
    if not dt:
        return "?"
    mins = max(0, int((NOW - dt).total_seconds() // 60))
    if mins < 60:
        return "%dm" % mins
    if mins < 60 * 48:
        return "%dh" % (mins // 60)
    return "%dd" % (mins // 1440)


def age_minutes(ts):
    dt = parse_ts(ts) if isinstance(ts, str) else ts
    return None if not dt else max(0, int((NOW - dt).total_seconds() // 60))


def flat(s, n):
    """One-line, length-capped. Notes/comments in this ledger run to
    thousands of characters; printing them raw destroys the brief."""
    if not s:
        return ""
    s = re.sub(r"\s+", " ", str(s)).strip()
    return s if len(s) <= n else s[: n - 1] + "…"


# ---------------------------------------------------------------- collect

def collect(limit_next, recent_days, closed_scan):
    d = {"errors": []}

    def attempt(name, fn):
        try:
            d[name] = fn()
        except BrError as e:
            d[name] = None
            d["errors"].append("%s: %s" % (name, e))

    attempt("coord", lambda: run_json(BR, ["coordination", "status", "--json"]))
    attempt("sched", lambda: run_json(
        BR, ["scheduler", "--limit", str(max(limit_next * 3, 12)), "--json"]))
    attempt("ready", lambda: issues_of(run_json(BR, ["ready", "--json"])))
    attempt("blocked", lambda: issues_of(run_json(BR, ["blocked", "--json"])))
    attempt("closed", lambda: issues_of(run_json(
        BR, ["list", "-s", "closed", "--limit", str(closed_scan), "--json"])))
    return d


UNOWNED = "(unowned)"


def resolve_owners(d, cap=25):
    """`br coordination status` reports only `assignee`, never `owner`, and
    `br list` omits owner too - only `br show <id>` has it. So a bead with an
    owner but no assignee is reported as "unassigned", which is how held work
    gets mistaken for free work. Backfill owner for those claims.

    Bounded by `cap` because it costs one `br show` per unassigned claim.
    """
    claims = (d.get("coord") or {}).get("claims") or []
    pending = [c for c in claims if not (c.get("assessment") or {}).get("assignee")]
    d["owner_resolution"] = {"needed": len(pending), "resolved": 0, "capped": False}
    if len(pending) > cap:
        pending, d["owner_resolution"]["capped"] = pending[:cap], True
    for c in pending:
        iid = (c.get("issue") or {}).get("id")
        if not iid:
            continue
        try:
            payload = run_json(BR, ["show", iid, "--json"], timeout=30)
        except BrError:
            continue                      # leave it reading as unassigned
        issue = payload[0] if isinstance(payload, list) and payload else payload
        if isinstance(issue, dict) and issue.get("owner"):
            c.setdefault("assessment", {})["resolved_owner"] = issue["owner"]
            d["owner_resolution"]["resolved"] += 1


def holder_of(assessment):
    """(name, is_owner_only). An owner with no assignee still holds the work."""
    a = assessment or {}
    if a.get("assignee"):
        return a["assignee"], False
    if a.get("resolved_owner"):
        return a["resolved_owner"], True
    return UNOWNED, False


def index_status(d):
    """id -> status, for resolving what a blocker actually is."""
    idx = {}
    for bucket in ("ready", "blocked", "closed"):
        for i in d.get(bucket) or []:
            if i.get("id"):
                idx[i["id"]] = i.get("status")
    for c in ((d.get("coord") or {}).get("claims") or []):
        i = c.get("issue") or {}
        if i.get("id"):
            idx[i["id"]] = i.get("status")
    return idx


# ---------------------------------------------------------------- sections

def sec_workspace(d, out):
    coord = d.get("coord") or {}
    s = coord.get("summary") or {}
    w = s.get("workspace") or {}
    out.append("## WORKSPACE")
    if not w:
        out.append("  (br coordination status unavailable)")
        return
    out.append("  open %s | ready %s | in_progress %s | blocked %s | deferred %s | closed %s"
               % (w.get("open", "?"), w.get("ready", "?"), w.get("in_progress", "?"),
                  w.get("blocked", "?"), w.get("deferred", "?"), w.get("closed", "?")))
    bits = []
    for k, label in (("total_claims", "claims"), ("unassigned", "unassigned"),
                     ("stale_candidate", "stale"), ("abandoned_likely", "abandoned"),
                     ("blocked_by_active_reservation", "blocked-by-reservation"),
                     ("ambiguous", "ambiguous")):
        if s.get(k):
            bits.append("%s %s" % (s[k], label))
    if bits:
        out.append("  " + " | ".join(bits))


CLASS_MARK = {
    "fresh": " ", "unassigned": "?", "no_mail_snapshot": "~",
    "stale_candidate": "!", "abandoned_likely": "!!", "ambiguous": "?",
}

# `inspect_mail` is what the scheduler recommends for every claim when the
# Agent Mail sidecar has no snapshot; printing it 25 times says nothing.
BORING_ACTIONS = {"observe", "inspect_mail", ""}


def sec_inflight(d, out, me, show):
    """Who is holding what. This is the 'don't collide' section."""
    coord = d.get("coord") or {}
    claims = coord.get("claims") or []
    out.append("")
    out.append("## IN FLIGHT  (%d claim%s)" % (len(claims), "" if len(claims) == 1 else "s"))
    if not claims:
        out.append("  nothing claimed")
        return set()

    by_agent = {}
    for c in claims:
        name, _ = holder_of(c.get("assessment"))
        by_agent.setdefault(name, []).append(c)

    hot_labels = set()
    # Agents with the most claims first; genuinely unowned last (up for grabs).
    def order(kv):
        return (kv[0] == UNOWNED, -len(kv[1]), kv[0])

    for agent, cs in sorted(by_agent.items(), key=order):
        mine = (me and agent == me)
        kind = (cs[0].get("assessment") or {}).get("owner_kind") or "?"
        # owner-only holders never appear in br's own `assignee` field, so say
        # so - otherwise the grouping looks like it disagrees with br.
        via = " via owner" if all(holder_of(c.get("assessment"))[1] for c in cs) else ""
        out.append("  %s%s  [%s%s]  %d claim%s"
                   % (agent, "  <-- you" if mine else "", kind, via,
                      len(cs), "" if len(cs) == 1 else "s"))
        cs.sort(key=lambda c: age_minutes((c.get("assessment") or {}).get("updated_at")) or 0)
        for c in cs[:show]:
            i = c.get("issue") or {}
            a = c.get("assessment") or {}
            cls = a.get("classification") or "?"
            act = a.get("recommended_action") or ""
            labels = i.get("labels") or []
            if not mine:
                hot_labels.update(labels)
            owner_only = holder_of(a)[1]
            # br classifies owner-held work "unassigned" because it only looks
            # at `assignee`. Say who really holds it rather than repeat that.
            mark = "o" if owner_only else CLASS_MARK.get(cls, " ")
            shown_cls = "owner=%s" % agent if owner_only else cls
            out.append("    %-2s %s  P%s  idle %s  (%s)"
                       % (mark, i.get("id", "?"), i.get("priority", "?"),
                          age(a.get("updated_at")), shown_cls))
            out.append("        %s" % flat(i.get("title"), 90))
            if labels:
                out.append("        labels: %s" % ",".join(labels[:6]))
            com = (i.get("latest_comments") or [])
            if com:
                out.append("        last note: %s" % flat(com[-1].get("text"), 150))
            if c.get("reclaim_allowed_by_policy"):
                out.append("        RECLAIMABLE by policy%s"
                           % (" (needs human confirm)" if c.get("required_human_confirmation") else ""))
            for cmd in (c.get("suggested_commands") or [])[:2]:
                out.append("        -> %s" % flat(cmd, 110))
            if act not in BORING_ACTIONS:
                out.append("        action: %s" % act)
        if len(cs) > show:
            out.append("       ... %d more" % (len(cs) - show))
    return hot_labels


def recent_window(d, days, exclude):
    dated = []
    for i in d.get("closed") or []:
        if exclude and set(i.get("labels") or []) & exclude:
            continue
        ts = i.get("closed_at") or i.get("updated_at")
        m = age_minutes(ts)
        if m is not None and m <= days * 1440:
            dated.append((m, i, ts))
    dated.sort(key=lambda t: t[0])
    return dated


def sec_recent(d, out, days, show, exclude):
    closed = d.get("closed") or []
    out.append("")
    dated = []
    for i in closed:
        if exclude and set(i.get("labels") or []) & exclude:
            continue
        ts = i.get("closed_at") or i.get("updated_at")
        m = age_minutes(ts)
        if m is not None:
            dated.append((m, i, ts))
    # br list --sort is not a recency sort here (it returned oldest-first even
    # with --sort updated -r), so order client-side.
    dated.sort(key=lambda t: t[0])
    window = [t for t in dated if t[0] <= days * 1440]
    out.append("## RECENTLY DONE  (last %dd: %d)" % (days, len(window)))
    if not window:
        out.append("  nothing closed in window")
        return
    for m, i, ts in window[:show]:
        out.append("  %s ago  %s  P%s" % (age(ts), i.get("id"), i.get("priority", "?")))
        out.append("        %s" % flat(i.get("title"), 90))
        if i.get("close_reason"):
            out.append("        proof: %s" % flat(i["close_reason"], 150))
    if len(window) > show:
        out.append("  ... %d more" % (len(window) - show))


def merge_blocked(d):
    """br blocked can emit the same id more than once; collapse by id and
    union the blocker sets."""
    merged = {}
    for i in d.get("blocked") or []:
        k = i.get("id")
        e = merged.setdefault(k, dict(i, blocked_by=[]))
        for b in i.get("blocked_by") or []:
            if b not in e["blocked_by"]:
                e["blocked_by"].append(b)
    return sorted(merged.values(), key=lambda i: (i.get("priority", 9), i.get("id", "")))


def classify_blockers(item, status):
    """-> (rendered parts, count of blockers that are not closed)."""
    parts, live = [], 0
    for b in item.get("blocked_by") or []:
        st = status.get(b)
        if st == "closed":
            parts.append("%s(closed)" % b)
        else:
            live += 1
            parts.append("%s(%s)" % (b, st or "?"))
    return parts, live


def sec_blocked(d, out, show):
    status = index_status(d)
    items = merge_blocked(d)
    out.append("")
    out.append("## BLOCKED  (%d)" % len(items))
    if not items:
        out.append("  nothing blocked")
        return

    freed = []
    for i in items[:show]:
        bs = i.get("blocked_by") or []
        parts, live = classify_blockers(i, status)
        if bs and live == 0:
            freed.append(i.get("id"))
        out.append("  %s%s  P%s  %s"
                   % ("[FREE] " if bs and live == 0 else "", i.get("id"),
                      i.get("priority", "?"), flat(i.get("title"), 70)))
        out.append("        waits on: %s" % flat(", ".join(parts), 150))
    if len(items) > show:
        out.append("  ... %d more" % (len(items) - show))
    if freed:
        out.append("")
        out.append("  ^ [FREE] = every blocker is closed; these should be re-checked")
        out.append("    (br blocked still lists them: %s)" % ", ".join(freed[:5]))


def find_attention(d, me):
    """The things a human or an incoming agent should look at before anything
    else: dead claims, blockers nobody is moving, and blocked items that are
    actually free."""
    coord = d.get("coord") or {}
    claims = coord.get("claims") or []
    status = index_status(d)
    holder = {}
    for c in claims:
        i, a = c.get("issue") or {}, c.get("assessment") or {}
        if i.get("id"):
            name, _ = holder_of(a)
            holder[i["id"]] = (name, a.get("updated_age_minutes"),
                               a.get("classification"))

    items = []
    for c in claims:
        a = c.get("assessment") or {}
        i = c.get("issue") or {}
        cls = a.get("classification")
        name, owner_only = holder_of(a)
        if cls in ("stale_candidate", "abandoned_likely"):
            items.append("STALE CLAIM  %s held by %s%s, idle %s (%s)%s"
                         % (i.get("id"), name, " (owner)" if owner_only else "",
                            age(a.get("updated_at")), cls,
                            "  RECLAIMABLE" if c.get("reclaim_allowed_by_policy") else ""))

    for i in merge_blocked(d):
        bs = i.get("blocked_by") or []
        _, live = classify_blockers(i, status)
        if bs and live == 0:
            items.append("FALSE BLOCK  %s: all %d blocker(s) closed, still listed blocked"
                         % (i.get("id"), len(bs)))
            continue
        # A P0/P1 waiting on something whose holder has gone quiet is the
        # highest-value thing to escalate.
        for b in bs:
            h = holder.get(b)
            if h and h[1] is not None and h[1] >= 1440 and (i.get("priority", 9) <= 1):
                items.append("STALLED CHAIN  P%s %s waits on %s, held by %s idle %dh"
                             % (i.get("priority"), i.get("id"), b, h[0], h[1] // 60))
                break
    return items


def sec_attention(d, out, me, show):
    items = find_attention(d, me)
    if not items:
        return
    out.append("")
    out.append("## ATTENTION  (%d)" % len(items))
    for line in items[: show * 2]:
        out.append("  * %s" % line)
    if len(items) > show * 2:
        out.append("  ... %d more" % (len(items) - show * 2))


def hot_labels_of(d, me):
    """Labels currently occupied by someone who is not me. An owner counts as
    occupying the lane even when br reports no assignee - that distinction is
    what made this miss cno's held nanocodex work."""
    hot = set()
    for c in ((d.get("coord") or {}).get("claims") or []):
        name, _ = holder_of(c.get("assessment"))
        if name == UNOWNED or (me and name == me):
            continue
        hot.update((c.get("issue") or {}).get("labels") or [])
    return hot


def candidates(d, me, hot_labels, avoid_domains):
    """Scheduler picks that are actually takeable, each with its warnings."""
    sched = d.get("sched") or {}
    claimed = {(c.get("issue") or {}).get("id")
               for c in ((d.get("coord") or {}).get("claims") or [])}
    outp = []
    for r in sched.get("recommendations") or []:
        i = r.get("issue") or {}
        ev = r.get("evidence") or {}
        iid = i.get("id")
        # Held by someone else -> not a pick, no matter how it scores.
        if iid in claimed and i.get("status") == "in_progress":
            continue
        dc = ev.get("domain_contention") or {}
        dom = dc.get("domain")
        warn = []
        # Collide on any shared label, not just the primary domain: two agents
        # in `security` are as likely to conflict as two in `agent-runtime`.
        clash = sorted(set(dc.get("labels") or ([dom] if dom else [])) & hot_labels)
        if avoid_domains and clash:
            warn.append("another agent is already in %s" % ", ".join(clash[:3]))
        stale = ev.get("stale_claim") or {}
        if stale.get("assignee") and stale.get("assignee") != me:
            warn.append("last touched by %s" % stale["assignee"])
        outp.append((r, warn))
    return outp


def sec_next(d, out, limit, me, hot_labels, avoid_domains):
    sched = d.get("sched") or {}
    recs = sched.get("recommendations") or []
    out.append("")
    out.append("## NEXT UP  (%d ready candidate%s scored)"
               % (sched.get("candidate_count", len(recs)),
                  "" if sched.get("candidate_count") == 1 else "s"))
    if not recs:
        out.append("  scheduler returned nothing; fall back to: br ready --json")
        return

    shown = 0
    for r, warn in candidates(d, me, hot_labels, avoid_domains):
        i = r.get("issue") or {}
        ev = r.get("evidence") or {}
        iid = i.get("id")
        dc = ev.get("domain_contention") or {}
        dom = dc.get("domain")

        shown += 1
        dep = ev.get("dependency_impact") or {}
        out.append("  #%s  score %s  %s  P%s"
                   % (r.get("rank"), r.get("score"), iid, i.get("priority", "?")))
        out.append("        %s" % flat(i.get("title"), 90))
        facts = []
        if dep.get("dependent_count"):
            facts.append("unblocks %d" % dep["dependent_count"])
        if dep.get("dependency_count"):
            facts.append("depends on %d" % dep["dependency_count"])
        if dom:
            facts.append("domain %s (%s ready there)"
                         % (dom, dc.get("candidate_count_in_domain", "?")))
        if (ev.get("fairness") or {}).get("unassigned"):
            facts.append("unassigned")
        if i.get("status") and i["status"] != "open":
            facts.append("status=%s" % i["status"])
        if facts:
            out.append("        %s" % " | ".join(facts))
        # Drop the scheduler's own bookkeeping line ("keeps fallback order N
        # but scores X") - it explains the ranking algorithm, not the work.
        reasons = [re.sub(r",\s*title:.*$", "", x) for x in (r.get("rationale") or [])
                   if "fallback order" not in x and "fallback rank" not in x]
        for line in reasons[:2]:
            out.append("        why: %s" % flat(line, 130))
        for w in warn:
            out.append("        CAUTION: %s" % w)
        out.append("        claim: br update %s --claim --actor \"$AGENT_NAME\" --json" % iid)
        if shown >= limit:
            break
    if not shown:
        out.append("  every scored candidate is already claimed; see IN FLIGHT")


# ---------------------------------------------------------------- main

def build_text(d, args):
    out = []
    ws = (d.get("coord") or {}).get("generated_at") or NOW.isoformat()
    out.append("# BEADS COORDINATION BRIEF   %s   cwd=%s" % (ws, os.getcwd()))
    if d["errors"]:
        out.append("")
        out.append("## DEGRADED  (some sources failed)")
        for e in d["errors"]:
            out.append("  ! %s" % e)
    out.append("")
    sec_workspace(d, out)
    sec_attention(d, out, args.agent, args.show)
    sec_inflight(d, out, args.agent, args.show)
    sec_recent(d, out, args.recent_days, args.show, args.exclude)
    sec_blocked(d, out, args.show)
    sec_next(d, out, args.limit, args.agent,
             hot_labels_of(d, args.agent), not args.ignore_domains)
    return "\n".join(out)


def build_pick(d, args):
    """Single best takeable pick. Prefers one with no collision warnings, and
    only falls back to a warned pick if nothing clean is left."""
    cands = candidates(d, args.agent, hot_labels_of(d, args.agent),
                       not args.ignore_domains)
    if not cands:
        scored = len((d.get("sched") or {}).get("recommendations") or [])
        return None, ("no ready work at all in this workspace"
                      if scored == 0 else
                      "no takeable candidate: all %d scored issues are already claimed"
                      % scored)
    clean = [c for c in cands if not c[1]]
    r, warn = (clean or cands)[0]
    i = r.get("issue") or {}
    ev = r.get("evidence") or {}
    dep = ev.get("dependency_impact") or {}
    lines = [
        "%s  P%s  score %s" % (i.get("id"), i.get("priority", "?"), r.get("score")),
        "  %s" % flat(i.get("title"), 100),
        "  unblocks %s | %s" % (dep.get("dependent_count", 0),
                                "uncontended" if not warn else "; ".join(warn)),
        "  br update %s --claim --actor \"%s\" --json"
        % (i.get("id"), args.agent or "$AGENT_NAME"),
        "  br show %s --json" % i.get("id"),
    ]
    return "\n".join(lines), None


def build_json(d, args):
    coord = d.get("coord") or {}
    sched = d.get("sched") or {}
    claims = coord.get("claims") or []
    closed = [{"id": i.get("id"), "title": i.get("title"),
               "closed_at": ts, "close_reason": flat(i.get("close_reason"), 300)}
              for _, i, ts in recent_window(d, args.recent_days, args.exclude)]
    return {
        "generated_at": NOW.isoformat(),
        "cwd": os.getcwd(),
        "errors": d["errors"],
        "attention": find_attention(d, args.agent),
        "workspace": (coord.get("summary") or {}).get("workspace", {}),
        "coordination_summary": coord.get("summary", {}),
        "owner_resolution": d.get("owner_resolution", {}),
        "in_flight": [{
            "id": (c.get("issue") or {}).get("id"),
            "title": (c.get("issue") or {}).get("title"),
            "assignee": (c.get("assessment") or {}).get("assignee"),
            "owner": (c.get("assessment") or {}).get("resolved_owner"),
            "holder": holder_of(c.get("assessment"))[0],
            "held_via_owner": holder_of(c.get("assessment"))[1],
            "owner_kind": (c.get("assessment") or {}).get("owner_kind"),
            "idle_minutes": (c.get("assessment") or {}).get("updated_age_minutes"),
            "classification": (c.get("assessment") or {}).get("classification"),
            "reclaimable": c.get("reclaim_allowed_by_policy"),
            "labels": (c.get("issue") or {}).get("labels", []),
        } for c in claims],
        "recently_done": closed[: args.show],
        "blocked": [{"id": i.get("id"), "title": i.get("title"),
                     "priority": i.get("priority"),
                     "blocked_by": i.get("blocked_by", []),
                     "live_blockers": classify_blockers(i, index_status(d))[1]}
                    for i in merge_blocked(d)],
        "next_up": [{
            "rank": r.get("rank"), "score": r.get("score"),
            "id": (r.get("issue") or {}).get("id"),
            "title": (r.get("issue") or {}).get("title"),
            "priority": (r.get("issue") or {}).get("priority"),
            "status": (r.get("issue") or {}).get("status"),
            "rationale": r.get("rationale", []),
            "evidence": r.get("evidence", {}),
        } for r in (sched.get("recommendations") or [])[: args.limit]],
    }


def main():
    ap = argparse.ArgumentParser(description="Beads swarm coordination brief")
    ap.add_argument("--agent", default=os.environ.get("AGENT_NAME"),
                    help="your actor name; marks your own claims and mutes self-collision warnings")
    ap.add_argument("--limit", type=int, default=5, help="how many NEXT UP picks (default 5)")
    ap.add_argument("--show", type=int, default=6, help="rows per section (default 6)")
    ap.add_argument("--recent-days", type=int, default=3, help="RECENTLY DONE window (default 3)")
    ap.add_argument("--closed-scan", type=int, default=400,
                    help="how many closed issues to pull before filtering (default 400)")
    ap.add_argument("--ignore-domains", action="store_true",
                    help="do not warn when a pick shares a label with another agent's claim")
    ap.add_argument("--exclude-label", action="append", default=[], metavar="LABEL",
                    help="drop issues carrying this label from RECENTLY DONE (repeatable); "
                         "use it to mute bot-generated self-test beads")
    ap.add_argument("--no-resolve-owner", action="store_true",
                    help="skip the per-claim `br show` that backfills owner for claims br "
                         "reports as unassigned; faster, but owner-held work will read as free")
    ap.add_argument("--pick", action="store_true",
                    help="print only the single best takeable issue + its claim command; "
                         "exit 3 if nothing is takeable")
    ap.add_argument("--json", action="store_true", help="machine-readable output")
    args = ap.parse_args()
    args.exclude = set(args.exclude_label)

    if not shutil.which(BR):
        sys.stderr.write("error: %s not on PATH\n" % BR)
        return 127

    d = collect(args.limit, args.recent_days, args.closed_scan)
    if not args.no_resolve_owner:
        resolve_owners(d)
    if all(d.get(k) is None for k in ("coord", "sched", "ready", "blocked", "closed")):
        sys.stderr.write("error: no beads data could be read from %s\n" % os.getcwd())
        for e in d["errors"]:
            sys.stderr.write("  %s\n" % e)
        return 1

    if args.pick:
        text, err = build_pick(d, args)
        if err:
            sys.stderr.write("%s\n" % err)
            return 3
        print(text)
        return 0
    if args.json:
        print(json.dumps(build_json(d, args), indent=2))
    else:
        print(build_text(d, args))
    return 2 if d["errors"] else 0


if __name__ == "__main__":
    sys.exit(main())
