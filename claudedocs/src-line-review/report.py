#!/usr/bin/env python3
"""Render the src line-by-line review (aggregate.py output) as a Markdown report.

usage: report.py findings.json chunks.json out.md
"""
import collections
import json
import sys

FINDINGS, CHUNKS, OUT = sys.argv[1:4]
data = json.load(open(FINDINGS))
chunks = {c["id"]: c for c in json.load(open(CHUNKS))}
findings = data["findings"]
OPUS = {f"c{i:03d}" for i in range(1, 23)}
SEV_ORDER = {"high": 0, "medium": 1, "low": 2, "info": 3}

kept = [f for f in findings if f["verdict"] in ("confirmed", "plausible")]
unverified = [f for f in findings if f["verdict"] == "unverified"]
refuted = [f for f in findings if f["verdict"] == "refuted"]
shown = kept + unverified  # unverified stays visible, clearly labelled


def loc(f):
    return f"[{f['file']}:{f['line']}]({f['file']}:{f['line']})"


def one_line(text, n=400):
    text = " ".join(str(text).split())
    return text if len(text) <= n else text[: n - 1] + "…"


def tag(f):
    v = f["verdict"]
    return {"confirmed": "", "plausible": " *(plausible)*", "unverified": " *(unverified)*"}.get(v, "")


total_lines = sum(s["end"] - s["start"] + 1 for c in chunks.values() for s in c["segments"])
files = {s["file"] for c in chunks.values() for s in c["segments"]}

# coverage: segments whose attested last line falls short of the segment end
short = []
for cid, c in chunks.items():
    cov = data["coverage"].get(cid, [])
    for s in c["segments"]:
        last = max([x.get("last_line_read", 0) for x in cov
                    if x["file"] == s["file"] and x["start_line"] <= s["end"] and x["end_line"] >= s["start"]] or [0])
        if last < s["end"] - 2:
            short.append((cid, s["file"], s["start"], s["end"], last))

per_chunk = collections.Counter(f["chunk"] for f in findings)
opus_counts = [per_chunk[c] for c in sorted(chunks) if c in OPUS]
sonnet_counts = [per_chunk[c] for c in sorted(chunks) if c not in OPUS]

L = []
w = L.append
w("# src/ line-by-line review — commit 54b82903")
w("")
w("Every line of the root crate's `src/` at commit `54b82903` was assigned to a reviewer agent that read it in full,")
w("looking for **lines that make no sense** (logic errors, dead code, swallowed errors, misleading comments, stubs,")
w("copy-paste slips, security and concurrency defects) and for **can1357-style code**: reverse-engineer-grade")
w("low-level code (unsafe/FFI, raw syscalls, magic constants, hand-rolled LLM-output parsers, oh-my-pi/pi lineage),")
w("judged justified or unjustified. Each flagged line was then re-opened by an adversarial verifier that tried to refute it.")
w("")
w("## Scope and method")
w("")
w(f"- **Scope:** {len(files)} files, {total_lines:,} lines of `src/` (Rust plus two AGENTS.md files) in {len(chunks)} chunks of ≤7,000 lines,")
w("  plus a structural review of the 17,234-line generated fixture `src/company_os/operator_turn_routing_parity.json`.")
w("  Reviewed from a frozen `git archive` snapshot, so uncommitted edits from other sessions are **not** included and")
w("  line numbers refer to `54b82903`.")
w("- **Readers:** chunks c001–c022 on Claude Opus 5.5; c023–c118 and the JSON fixture on Claude Sonnet 5 (switched after a usage limit).")
w("- **Verifiers:** Claude Sonnet 5, one pass per chunk (batches of ≤40 findings), instructed to refute; verdicts are")
w("  *confirmed* (verified by reading the code), *plausible* (likely, depends on runtime context) or *refuted*.")
w("- **Not run:** no cargo build, clippy or tests (the disk had <2 GiB free). Findings are static-reading claims.")
w(f"- **Coverage attestation:** every reader reported the last line it read per segment; {len(short)} segment(s) fall short.")
for cid, fpath, s, e, last in short:
    w(f"  - {cid} `{fpath}` {s}-{e}: read to {last}")
w("")
w("## Headline numbers")
w("")
vc = collections.Counter(f["verdict"] for f in findings)
w(f"- Raw findings: **{len(findings):,}** → confirmed **{vc['confirmed']:,}**, plausible **{vc['plausible']}**, "
  f"refuted **{vc['refuted']}**, unverified **{vc['unverified']}**.")
sev = collections.Counter(f["severity"] for f in kept)
w(f"- Kept (confirmed + plausible) by severity: high **{sev['high']}**, medium **{sev['medium']}**, low **{sev['low']}**, info **{sev['info']}**.")
w("")
w("| Category | Kept | High |")
w("|---|---:|---:|")
cat = collections.Counter(f["category"] for f in kept)
cat_hi = collections.Counter(f["category"] for f in kept if f["severity"] == "high")
for c, n in cat.most_common():
    w(f"| {c} | {n} | {cat_hi[c]} |")
w("")
top = collections.Counter(f["file"] for f in kept).most_common(15)
w("Files with the most kept findings: " + ", ".join(f"`{p}` ({n})" for p, n in top) + ".")
w("")
w("## Caveats")
w("")
w(f"- **Sonnet readers under-report.** Opus chunks averaged {sum(opus_counts)/len(opus_counts):.1f} raw findings; "
  f"Sonnet chunks averaged {sum(sonnet_counts)/max(1,len(sonnet_counts)):.1f}. On adjacent `company_os/` code the drop is")
w("  from 15–39 per chunk (c008–c022) to 0–11 (c023–c072). Sonnet found more in the older top-level modules (c087–c118,")
w("  up to 29 per chunk), so the gap is sharpest on the careful `company_os/` code. Treat c023–c118 as **lower recall**.")
regrade = collections.Counter((f["reader_severity"], f["severity"]) for f in kept if f["reader_severity"] != f["severity"])
w(f"- **The verifier rarely disagreed:** it refuted {len(refuted)} of {len(findings):,} ({100*len(refuted)/max(1,len(findings)):.1f}%). A single Sonnet pass")
w("  that almost always agrees is weaker evidence than independent reproduction; reproduce high-severity items before fixing them.")
w("  It also re-graded severity: " + ", ".join(f"{a}→{b} {n}" for (a, b), n in sorted(regrade.items())) + ".")
SEEDS = [
    ("src/llm/engine.rs", 49), ("src/council/debate.rs", 217), ("src/cass/embedding.rs", 95),
    ("src/prolog_embedding_bridge.rs", 230), ("src/investigation_engine.rs", 526),
    ("src/reasoning_braid.rs", 291), ("src/personal/hypergraph_client.rs", 276),
    ("src/company_os/patch_registry.rs", 162), ("src/company_os/business_data.rs", 699),
    ("src/hyper_stigmergy.rs", 4152), ("src/dks/stigmergic_entity.rs", 684),
    ("src/lcm/operators.rs", 161), ("src/gateways/discord.rs", 121),
]
missed = [f"`{p}:{n}`" for p, n in SEEDS
          if not any(f["file"] == p and abs(f["line"] - n) <= 50 for f in findings)]
w(f"- **Known-positive check:** before the run, a pattern scan planted {len(SEEDS)} obvious stub/placeholder lines as seeds;")
w(f"  readers flagged {len(SEEDS) - len(missed)}/{len(SEEDS)} (within ±50 lines)." + (f" Missed: {', '.join(missed)}." if missed else ""))
w("- **Independent spot check** (read by the orchestrating session, not an agent): six high findings re-read against the")
w("  snapshot — `agent_core/transport.rs:75` + `loop_core.rs:225` (ids reset per parse, replay cache keyed by id),")
w("  `company_skills/expression_pack.rs:133` (`end + 6` after a 5-byte `\\n---\\n`; its own test at :548 expects `\"hello\\n\"`),")
w("  `bin/hsm_longmemeval_agent_chat.rs:761` (`contains(\"SUPPORTED\")` matches UNSUPPORTED), `http_governance.rs:262`")
w("  (no `adapter_type IS NULL`, unlike `http_ops.rs:2292`), `cxo_insights.rs:555` (`f64::EPSILON` threshold),")
w("  `memory_summaries.rs:14` (byte-offset slice). All six hold as described.")
if unverified:
    w(f"- {len(unverified)} unverified findings (verifier did not run for that batch) are listed with an *(unverified)* tag.")
w("")

by_sev = collections.defaultdict(list)
for f in shown:
    by_sev[f["severity"]].append(f)

w("## High severity")
w("")
for f in sorted(by_sev["high"], key=lambda f: (f["file"], f["line"])):
    w(f"- {loc(f)} — **{f['category']}**{tag(f)}: {one_line(f['explanation'])}")
    if f.get("verify_note"):
        w(f"  - verifier: {one_line(f['verify_note'], 300)}")
w("")

c13 = [f for f in shown if f["category"] == "can1357-style"]
w("## can1357-style code")
w("")
w("Low-level, reverse-engineer-style lines (the fingerprint of oh-my-pi's author). *Justified* = rationale present and")
w("the code is correct; *unjustified* = cargo-culted, wrong, or brittle without a guard.")
w("")
for label in ("unjustified", "justified"):
    group = sorted([f for f in c13 if f.get("can1357_verdict") == label], key=lambda f: (SEV_ORDER[f["severity"]], f["file"], f["line"]))
    w(f"### {label.capitalize()} ({len(group)})")
    w("")
    for f in group:
        w(f"- {loc(f)} [{f['severity']}]{tag(f)}: {one_line(f['explanation'], 320)}")
    w("")
other = [f for f in c13 if f.get("can1357_verdict") not in ("justified", "unjustified")]
if other:
    w(f"### Unlabelled ({len(other)})")
    w("")
    for f in other:
        w(f"- {loc(f)} [{f['severity']}]{tag(f)}: {one_line(f['explanation'], 320)}")
    w("")


def by_file_section(title, items):
    w(f"## {title} ({len(items)})")
    w("")
    grouped = collections.defaultdict(list)
    for f in items:
        grouped[f["file"]].append(f)
    for path in sorted(grouped):
        w(f"### `{path}`")
        w("")
        for f in sorted(grouped[path], key=lambda f: f["line"]):
            w(f"- [{f['line']}]({path}:{f['line']}) **{f['category']}**{tag(f)}: {one_line(f['explanation'], 320)}")
        w("")


by_file_section("Medium severity", [f for f in by_sev["medium"] if f["category"] != "can1357-style"])
by_file_section("Low severity", [f for f in by_sev["low"] if f["category"] != "can1357-style"])
info_other = [f for f in by_sev["info"] if f["category"] != "can1357-style"]
if info_other:
    by_file_section("Info", info_other)

w(f"## Refuted by the verifier ({len(refuted)})")
w("")
for f in sorted(refuted, key=lambda f: (f["file"], f["line"])):
    w(f"- {loc(f)} ({f['category']}/{f['reader_severity']}): {one_line(f['explanation'], 200)} — *refuted:* {one_line(f.get('verify_note', ''), 220)}")
w("")
w("## Reader notes per chunk")
w("")
for cid in sorted(data["notes"]):
    segs = chunks.get(cid, {}).get("segments", [])
    span = f"`{segs[0]['file']}` → `{segs[-1]['file']}`" if segs else ""
    model = "Opus 5.5" if cid in OPUS else "Sonnet 5"
    w(f"- **{cid}** ({model}, {per_chunk[cid]} raw) {span}: {one_line(data['notes'][cid], 500)}")
w("")
open(OUT, "w").write("\n".join(L))
print(f"wrote {OUT}: {len(L)} lines; kept={len(kept)} unverified={len(unverified)} refuted={len(refuted)} short={len(short)}")
