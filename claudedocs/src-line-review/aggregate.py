#!/usr/bin/env python3
"""Aggregate the src line-by-line review workflow journal into JSON + stats.

Reader results: labels read:/read-retry:/gap:<chunk>. Verifier results: verify:<chunk>[.<batch>],
whose verdict `index` is the position in the chunk's merged finding list (reader, then gap pass).
"""
import collections
import json
import sys

JOURNAL = sys.argv[1]
OUT = sys.argv[2]

label_of = {}
results = {}  # agentId -> result (latest wins)
order = []
for line in open(JOURNAL):
    d = json.loads(line)
    t = d.get("type")
    if t == "started":
        label_of[d["agentId"]] = d.get("label")
    elif t == "result":
        results[d["agentId"]] = d.get("result")
        order.append(d["agentId"])

by_label = {}
for aid in order:
    lab = label_of.get(aid)
    if lab is not None:
        by_label[lab] = results[aid]

chunks = sorted({l.split(":", 1)[1].split(".")[0] for l in by_label})
merged = []
coverage = {}
notes = {}
missing_reader = []
unverified_chunks = []
for c in chunks:
    reader = by_label.get("read:" + c) or by_label.get("read-retry:" + c)
    if not reader:
        missing_reader.append(c)
        continue
    findings = list(reader.get("findings", []))
    cov = list(reader.get("coverage", []))
    note = reader.get("chunk_notes", "")
    gap = by_label.get("gap:" + c)
    if gap:
        findings += gap.get("findings", [])
        cov += gap.get("coverage", [])
        note += " | gap pass: " + gap.get("chunk_notes", "")
    coverage[c] = cov
    notes[c] = note
    verdicts = {}
    vlabels = [l for l in by_label if l == "verify:" + c or l.startswith("verify:" + c + ".")]
    for vl in vlabels:
        for v in by_label[vl].get("verdicts", []):
            verdicts[v["index"]] = v
    if findings and not vlabels:
        unverified_chunks.append(c)
    for i, f in enumerate(findings):
        v = verdicts.get(i)
        rec = dict(f)
        rec["chunk"] = c
        rec["reader_severity"] = f.get("severity")
        if v:
            rec["verdict"] = v["verdict"]
            rec["severity"] = v.get("severity", f.get("severity"))
            rec["verify_note"] = v.get("note", "")
            if v.get("corrected_line"):
                rec["line"] = v["corrected_line"]
            if v.get("can1357_verdict"):
                rec["can1357_verdict"] = v["can1357_verdict"]
        else:
            rec["verdict"] = "unverified"
        merged.append(rec)

json.dump({"findings": merged, "coverage": coverage, "notes": notes,
           "missing_reader": missing_reader, "unverified_chunks": unverified_chunks},
          open(OUT, "w"), indent=1)

vc = collections.Counter(f["verdict"] for f in merged)
kept = [f for f in merged if f["verdict"] in ("confirmed", "plausible")]
print("chunks with reader result:", len(chunks) - len(missing_reader), "missing:", missing_reader)
print("chunks with findings but no verifier:", unverified_chunks)
print("raw findings:", len(merged), dict(vc))
print("kept by severity:", dict(collections.Counter(f["severity"] for f in kept)))
print("kept by category:", dict(collections.Counter(f["category"] for f in kept).most_common()))
c13 = [f for f in kept if f["category"] == "can1357-style"]
print("can1357-style kept:", len(c13), dict(collections.Counter(f.get("can1357_verdict") for f in c13)))

# Known positives seeded from a pattern scan before the run (stub/placeholder phrases).
SEEDS = [
    ("src/llm/engine.rs", 49), ("src/council/debate.rs", 217), ("src/cass/embedding.rs", 95),
    ("src/prolog_embedding_bridge.rs", 230), ("src/investigation_engine.rs", 526),
    ("src/reasoning_braid.rs", 291), ("src/personal/hypergraph_client.rs", 276),
    ("src/company_os/patch_registry.rs", 162), ("src/company_os/business_data.rs", 699),
    ("src/hyper_stigmergy.rs", 4152), ("src/dks/stigmergic_entity.rs", 684),
    ("src/lcm/operators.rs", 161), ("src/gateways/discord.rs", 121),
]
hit = 0
for path, ln in SEEDS:
    # A reader may anchor the finding on the function rather than the comment, so allow +/-50 lines.
    near = [f for f in merged if f["file"] == path and abs(f["line"] - ln) <= 50]
    hit += bool(near)
    print("seed", path, ln, "->", [(f["line"], f["category"], f["verdict"]) for f in near] or "MISSED")
print(f"seed recall: {hit}/{len(SEEDS)}")
