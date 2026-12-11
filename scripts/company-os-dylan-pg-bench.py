#!/usr/bin/env python3
"""Run source SQL and DYLAN on public benchmark vectors in an isolated database."""

import argparse
import json
import math
import re
import shutil
import statistics
import struct
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dylan", type=Path, required=True)
    parser.add_argument("--embeddings", type=Path, required=True)
    parser.add_argument("--corpus", type=Path, required=True)
    parser.add_argument("--postgres-bin", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists():
        parser.error("refusing to overwrite an existing output")
    root = ROOT
    exe = str(args.dylan.resolve(strict=True))
    pg = args.postgres_bin.resolve(strict=True)
    psql = str(pg / "psql")
    w = Path(tempfile.mkdtemp(prefix="dylan-pg-", dir="/private/tmp"))
    data_dir = w / "data"
    started = False
    try:
        subprocess.run(
            [
                str(pg / "initdb"),
                "-D",
                str(data_dir),
                "--auth=trust",
                "--no-locale",
                "-E",
                "UTF8",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        subprocess.run(
            [
                str(pg / "pg_ctl"),
                "-D",
                str(data_dir),
                "-l",
                str(w / "server.log"),
                "-o",
                f"-c listen_addresses='' -k {w} -p 58537",
                "-w",
                "start",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        started = True
        data = json.loads((args.embeddings).read_text())
        questions = json.loads((args.corpus).read_text())
        ids = sorted(data["sessions"])
        pos = {x: i for i, x in enumerate(ids)}
        assert len(ids) == 940 and len(questions) == 500
        company = "00000000-0000-0000-0000-000000000001"
        zero = "00000000-0000-0000-0000-000000000000"

        def vnorm(row):
            row = [struct.unpack("<f", struct.pack("<f", x))[0] for x in row[:768]]
            n = math.sqrt(sum(x * x for x in row))
            assert n > 0
            return [struct.unpack("<f", struct.pack("<f", x / n))[0] for x in row]

        def vtext(row):
            return "[" + ",".join(format(x, ".9g") for x in row) + "]"

        base = [vnorm(data["sessions"][k]) for k in ids]
        query = [vnorm(data["queries"][q["question_id"]]) for q in questions]
        anchors = [pos[q["answer_session_ids"][0]] for q in questions]
        uid = [str(uuid.UUID(int=i + 1)) for i in range(len(ids))]
        byuid = {u: i for i, u in enumerate(uid)}
        with (w / "base.fvecs").open("wb") as f, (w / "base.csv").open("w") as labels:
            for i, v in enumerate(base):
                f.write(struct.pack("<i768f", 768, *v))
                labels.write(f"1,{2 + i % 10},{12 + i % 100}\n")
        with (w / "query.fvecs").open("wb") as f:
            for v in query:
                f.write(struct.pack("<i768f", 768, *v))
        t = time.perf_counter()
        subprocess.run(
            [
                exe,
                "build",
                "--vectors",
                str(w / "base.fvecs"),
                "--labels",
                str(w / "base.csv"),
                "--label-num",
                "111",
                "--capacity",
                "940",
                "--output",
                str(w / "dylan.ind3"),
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        build_seconds = time.perf_counter() - t
        sql = """CREATE EXTENSION vector; CREATE TABLE company_memory_entries(id uuid primary key, company_id uuid, embedding_vec vector(768), embedding_space text, embedding_surface text, embedding_source_digest text, title text, body text, summary_l0 text, summary_l1 text, scope text, company_agent_id uuid, project_id uuid, is_latest boolean, entity_type text, entity_id text, context_key text, artifact_type text, valid_from timestamptz, valid_to timestamptz, document_date timestamptz, event_date timestamptz);
        CREATE FUNCTION company_memory_entry_embedding_digest(text,text,text,text) RETURNS text LANGUAGE sql IMMUTABLE AS $$ SELECT 'valid'::text $$;
        CREATE FUNCTION company_project_ancestry(uuid,uuid) RETURNS uuid[] LANGUAGE sql IMMUTABLE AS $$ SELECT ARRAY[$2] $$;
        COPY company_memory_entries(id,company_id,embedding_vec,embedding_space,embedding_surface,embedding_source_digest,title,body,scope,is_latest,entity_id,context_key) FROM STDIN;\n"""
        rows = "".join(
            f"{uid[i]}\t{company}\t{vtext(v)}\tbench\tl0_l1\tvalid\ttitle\tbody\tshared\tt\titem{i % 100}\tgroup{i % 10}\n"
            for i, v in enumerate(base)
        )
        cmd = [
            psql,
            "-X",
            "-q",
            "-v",
            "ON_ERROR_STOP=1",
            "-h",
            str(w),
            "-p",
            "58537",
            "-d",
            "postgres",
        ]
        subprocess.run(
            cmd,
            input=sql + rows + "\\.\nANALYZE company_memory_entries;\n",
            text=True,
            capture_output=True,
            check=True,
        )
        source = (root / "src/company_os/company_memory_hybrid.rs").read_text()
        fragment = source.split("async fn entry_vector_scored_ids(", 1)[1]
        sqlquery = fragment.split('r#"', 1)[1].split('"#', 1)[0]
        assert (
            "embedding_vec <=> $14::vector" in sqlquery
            and "context_key = $7" in sqlquery
        )
        paramtypes = "uuid,text,uuid,boolean,text,text,text,text,timestamptz,timestamptz,timestamptz,timestamptz,timestamptz,vector,integer,text"
        version = subprocess.run(
            cmd
            + [
                "-A",
                "-t",
                "-c",
                "SELECT extversion FROM pg_extension WHERE extname='vector'",
            ],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        output = {
            "scope": "actual entry-vector SQL on isolated fixture, not Company OS runtime",
            "session_vectors": len(ids),
            "queries": len(questions),
            "dims": 768,
            "pgvector_version": version,
            "dylan_build_seconds": build_seconds,
            "filters": {},
        }
        for name, div, label_offset in [
            ("all", 1, 1),
            ("ten_percent", 10, 2),
            ("one_percent", 100, 12),
        ]:
            label_path = w / (name + ".csv")
            label_path.write_text(
                "".join(
                    f"{1 if div == 1 else label_offset + a % div}\n" for a in anchors
                )
            )
            commands = (
                "PREPARE memory_vector("
                + paramtypes
                + ") AS "
                + sqlquery
                + ";\n\\timing on\n"
            )
            for i, v in enumerate(query):
                entity = "NULL" if div != 100 else "'item" + str(anchors[i] % 100) + "'"
                context = "NULL" if div != 10 else "'group" + str(anchors[i] % 10) + "'"
                commands += f"\\echo QUERY_{i}\nEXECUTE memory_vector('{company}','shared','{zero}',false,NULL,{entity},{context},NULL,NULL,NULL,NULL,NULL,NULL,'{vtext(v)}',10,'bench');\n"
            t = time.perf_counter()
            proc = subprocess.run(
                cmd + ["-A", "-t", "-F", "|"],
                input=commands,
                text=True,
                capture_output=True,
                check=False,
            )
            pgwall = time.perf_counter() - t
            if proc.returncode:
                print("psql error:", proc.stderr[:2000], flush=True)
                raise SystemExit(proc.returncode)
            ranks = [[] for _ in questions]
            latency = []
            current = None
            for line in proc.stdout.splitlines():
                if line.startswith("QUERY_"):
                    current = int(line[6:])
                elif re.match(r"^Time: ", line):
                    latency.append(float(line.split()[1]))
                elif "|" in line:
                    idpart = line.split("|", 1)[0]
                    if idpart in byuid:
                        ranks[current].append(byuid[idpart])
            assert len(latency) == 500 and all(ranks)

            def relevance(out):
                recalls = []
                hits = []
                for q, found in zip(questions, out):
                    target = {pos[s] for s in q["answer_session_ids"] if s in pos}
                    assert target
                    n = len(target & set(found))
                    recalls.append(n / len(target))
                    hits.append(bool(n))
                return {
                    "recall_at_10": sum(recalls) / len(recalls),
                    "hit_at_10": sum(hits) / len(hits),
                }

            searchbase = [
                exe,
                "search",
                "--index",
                str(w / "dylan.ind3"),
                "--vectors",
                str(w / "query.fvecs"),
                "--labels",
                str(label_path),
                "--match",
                "containment",
                "--k",
                "10",
            ]
            arms = {}
            for mode, options in [
                ("exact", ["--exact", "1"]),
                ("ef32", ["--ef", "32"]),
                ("ef128", ["--ef", "128"]),
            ]:
                out = w / (name + "-" + mode + ".tsv")
                elapsed = []
                for j in range(4):
                    t = time.perf_counter()
                    subprocess.run(
                        searchbase + options + ["--output", str(out)],
                        capture_output=True,
                        text=True,
                        check=True,
                    )
                    dt = time.perf_counter() - t
                    if j:
                        elapsed.append(dt)
                vectors = [[] for _ in questions]
                for line in out.read_text().splitlines():
                    a = line.split("\t")
                    if len(a) >= 3 and a[0].isdigit():
                        vectors[int(a[0])].append(int(a[1]))
                assert all(vectors)
                if mode == "exact":
                    truth = vectors
                arms[mode] = {
                    "median_batch_seconds": statistics.median(elapsed),
                    "answer_metrics": relevance(vectors) if div == 1 else None,
                    "vs_pg_recall": sum(
                        len(set(a) & set(b)) / len(a) for a, b in zip(ranks, vectors)
                    )
                    / 500,
                }
                if mode != "exact":
                    arms[mode]["vs_dylan_exact_recall"] = (
                        sum(
                            len(set(a) & set(b)) / len(a)
                            for a, b in zip(truth, vectors)
                        )
                        / 500
                    )
            output["filters"][name] = {
                "pg": {
                    "wall_seconds": pgwall,
                    "median_ms": statistics.median(latency),
                    "p95_ms": sorted(latency)[474],
                    "answer_metrics": relevance(ranks) if div == 1 else None,
                },
                "dylan": arms,
            }
            print(name, json.dumps(output["filters"][name]), flush=True)
        with args.output.open("x") as result_file:
            result_file.write(json.dumps(output, indent=2) + "\n")

    finally:
        if started:
            subprocess.run(
                [str(pg / "pg_ctl"), "-D", str(data_dir), "-m", "fast", "-w", "stop"],
                check=True,
                capture_output=True,
                text=True,
            )
        shutil.rmtree(w)


if __name__ == "__main__":
    main()
