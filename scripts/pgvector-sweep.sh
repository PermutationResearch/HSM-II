#!/usr/bin/env bash
# Self-hosted "auto-optimize" for the memory vector index (bead hsm-2qca).
#
# Copies every embedded row of company_memory_entries_stored into a throwaway
# database on the same cluster, computes exact top-k ground truth by sequential
# scan, then measures recall@10, per-query latency, build time and index size
# for each candidate configuration: the current ivfflat, HNSW at two graph
# densities, HNSW over half-precision vectors (2x smaller), and HNSW over
# binary-quantized vectors with cosine rerank (32x smaller). Read-only against
# the source database. Writes runs/pgvector_sweep_<date>.json.
#
#   bash scripts/pgvector-sweep.sh
#   SOURCE_URL=postgres://... QUERIES=300 bash scripts/pgvector-sweep.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PSQL="${PSQL:-$(command -v psql || ls /opt/homebrew/Cellar/postgresql@16/*/bin/psql | head -1)}"
SRC="${SOURCE_URL:-postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os}"
DB="${SWEEP_DB:-hsm_embed_sweep}"
ADMIN="${ADMIN_URL:-${SRC%/*}/postgres}"
DST="${SRC%/*}/$DB"
QUERIES="${QUERIES:-200}"
K=10
OUT="$ROOT/runs/pgvector_sweep_$(date +%Y%m%d)${DEDUPE:+_dedupe}.json"
q() { "$PSQL" "$1" -X -v ON_ERROR_STOP=1 -At -c "$2"; }

echo "== throwaway database $DB"
"$PSQL" "$ADMIN" -X -At -c "DROP DATABASE IF EXISTS $DB" >/dev/null
"$PSQL" "$ADMIN" -X -At -c "CREATE DATABASE $DB" >/dev/null
q "$DST" "CREATE EXTENSION IF NOT EXISTS vector" >/dev/null
q "$DST" "CREATE TABLE vecs (id uuid PRIMARY KEY, v vector(768) NOT NULL)" >/dev/null
# DEDUPE=1 keeps one row per distinct body (newest), so a corpus flooded with
# repeated snapshots (bead hsm-pg2m) is measured as the retrieval corpus it
# effectively is, not as a pile of identical vectors whose neighbours tie.
if [[ "${DEDUPE:-0}" == "1" ]]; then
  COPY_SQL="SELECT DISTINCT ON (md5(coalesce(body,''))) id, embedding_vec FROM company_memory_entries_stored WHERE embedding_vec IS NOT NULL ORDER BY md5(coalesce(body,'')), updated_at DESC"
else
  COPY_SQL="SELECT id, embedding_vec FROM company_memory_entries_stored WHERE embedding_vec IS NOT NULL"
fi
"$PSQL" "$SRC" -X -At -c "\\copy ($COPY_SQL) TO STDOUT" \
  | "$PSQL" "$DST" -X -At -c "\\copy vecs FROM STDIN"
N=$(q "$DST" "SELECT count(*) FROM vecs")
echo "vectors copied: $N"
q "$DST" "CREATE TABLE queries AS SELECT row_number() OVER () AS qid, id, v FROM (SELECT id, v FROM vecs ORDER BY random() LIMIT $QUERIES) s" >/dev/null
q "$DST" "ANALYZE vecs" >/dev/null

q "$DST" "CREATE OR REPLACE FUNCTION run_queries(mode text, k int) RETURNS TABLE(qid bigint, ms double precision, ids uuid[], dists double precision[]) LANGUAGE plpgsql AS \$\$
DECLARE qr record; t0 timestamptz; r uuid[]; d double precision[];
BEGIN
  FOR qr IN SELECT * FROM queries ORDER BY qid LOOP
    t0 := clock_timestamp();
    IF mode = 'float' THEN
      SELECT array_agg(s.id ORDER BY s.d), array_agg(s.d ORDER BY s.d) INTO r, d FROM (SELECT id, v <=> qr.v AS d FROM vecs ORDER BY v <=> qr.v LIMIT k + 1) s;
    ELSIF mode = 'half' THEN
      SELECT array_agg(s.id ORDER BY s.d), array_agg(s.d ORDER BY s.d) INTO r, d FROM (SELECT id, (v::halfvec(768)) <=> (qr.v::halfvec(768)) AS d FROM vecs ORDER BY (v::halfvec(768)) <=> (qr.v::halfvec(768)) LIMIT k + 1) s;
    ELSIF mode = 'bit_rerank' THEN
      SELECT array_agg(s.id ORDER BY s.d), array_agg(s.d ORDER BY s.d) INTO r, d FROM (
        SELECT c.id, c.v <=> qr.v AS d FROM (
          SELECT id, v FROM vecs ORDER BY binary_quantize(v)::bit(768) <~> binary_quantize(qr.v)::bit(768) LIMIT (k + 1) * 10
        ) c ORDER BY c.v <=> qr.v LIMIT k + 1) s;
    END IF;
    qid := qr.qid; ms := extract(epoch FROM clock_timestamp() - t0) * 1000; ids := r; dists := d;
    RETURN NEXT;
  END LOOP;
END \$\$" >/dev/null

echo "== exact ground truth (sequential scan)"
q "$DST" "SET enable_indexscan = off; CREATE TABLE truth AS SELECT qid, ids, dists FROM run_queries('float', $K)" >/dev/null

run_config() {  # name | index DDL | session settings | mode
  local name="$1" ddl="$2" settings="$3" mode="$4"
  q "$DST" "DROP INDEX IF EXISTS sweep_idx" >/dev/null
  local t0 t1 build_s size
  t0=$(date +%s.%N)
  q "$DST" "SET maintenance_work_mem = '1GB'; $ddl" >/dev/null
  t1=$(date +%s.%N)
  build_s=$(python3 -c "print(round($t1 - $t0, 1))")
  size=$(q "$DST" "SELECT pg_size_pretty(pg_relation_size('sweep_idx'))")
  q "$DST" "$settings; COPY (SELECT r.qid, r.ms, r.ids, t.ids, r.dists, t.dists FROM run_queries('$mode', $K) r JOIN truth t USING (qid)) TO STDOUT" \
    > "$ROOT/runs/.sweep_$name.tsv"
  echo "$name|$build_s|$size"
}

echo "== configurations"
{
run_config "ivfflat_l100_p1"   "CREATE INDEX sweep_idx ON vecs USING ivfflat (v vector_cosine_ops) WITH (lists = 100)" "SET ivfflat.probes = 1" float
run_config "ivfflat_l100_p10"  "CREATE INDEX sweep_idx ON vecs USING ivfflat (v vector_cosine_ops) WITH (lists = 100)" "SET ivfflat.probes = 10" float
run_config "hnsw_m16_ef64_s40" "CREATE INDEX sweep_idx ON vecs USING hnsw (v vector_cosine_ops) WITH (m = 16, ef_construction = 64)" "SET hnsw.ef_search = 40" float
run_config "hnsw_m16_ef64_s100" "CREATE INDEX sweep_idx ON vecs USING hnsw (v vector_cosine_ops) WITH (m = 16, ef_construction = 64)" "SET hnsw.ef_search = 100" float
run_config "hnsw_m32_ef128_s100" "CREATE INDEX sweep_idx ON vecs USING hnsw (v vector_cosine_ops) WITH (m = 32, ef_construction = 128)" "SET hnsw.ef_search = 100" float
run_config "hnsw_halfvec_m16_s100" "CREATE INDEX sweep_idx ON vecs USING hnsw ((v::halfvec(768)) halfvec_cosine_ops) WITH (m = 16, ef_construction = 64)" "SET hnsw.ef_search = 100" half
run_config "hnsw_binary_rerank10x" "CREATE INDEX sweep_idx ON vecs USING hnsw ((binary_quantize(v)::bit(768)) bit_hamming_ops) WITH (m = 16, ef_construction = 64)" "SET hnsw.ef_search = 200" bit_rerank
} > "$ROOT/runs/.sweep_builds.txt"

python3 - "$ROOT/runs" "$OUT" "$N" "$QUERIES" "$K" <<'PY'
import sys, json, glob, os, statistics, datetime
runs, out, n, nq, k = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5])
builds = {l.split('|')[0]: (float(l.split('|')[1]), l.split('|')[2].strip()) for l in open(f"{runs}/.sweep_builds.txt") if '|' in l}
def parse_arr(s): return [x for x in s.strip('{}').split(',') if x]
results = []
for path in sorted(glob.glob(f"{runs}/.sweep_*.tsv")):
    name = os.path.basename(path)[len('.sweep_'):-4]
    recalls, id_recalls, lat = [], [], []
    for line in open(path):
        parts = line.rstrip('\n').split('\t')
        if len(parts) != 6:  # psql echoes command tags such as SET into COPY output
            continue
        qid, ms, ann, truth, ann_d, truth_d = parts
        a, t = parse_arr(ann)[:k+1], parse_arr(truth)[:k+1]
        ad, td = [float(x) for x in parse_arr(ann_d)][:k+1], [float(x) for x in parse_arr(truth_d)][:k+1]
        # drop the query vector itself (distance 0, present in the corpus)
        a, ad = a[1:], ad[1:]; t, td = t[1:], td[1:]
        # id recall (strict) and distance recall (robust to ties among duplicates):
        # an ANN hit counts when its distance is within the exact k-th distance.
        id_recall = len(set(a) & set(t)) / max(1, len(t))
        kth = td[-1] if td else 0.0
        dist_recall = sum(1 for x in ad if x <= kth + 1e-9) / max(1, len(td))
        recalls.append(dist_recall); id_recalls.append(id_recall); lat.append(float(ms))
    lat.sort()
    p50 = lat[len(lat)//2]; p95 = lat[int(len(lat)*0.95)-1]
    results.append({"config": name, "recall_at_10": round(statistics.mean(recalls), 4), "id_recall_at_10": round(statistics.mean(id_recalls), 4), "p50_ms": round(p50, 2), "p95_ms": round(p95, 2), "build_s": builds.get(name, (None, None))[0], "index_size": builds.get(name, (None, None))[1]})
    os.remove(path)
os.remove(f"{runs}/.sweep_builds.txt")
payload = {"generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(), "vectors": n, "queries": nq, "k": k, "dims": 768, "space": "cosine", "dedupe": os.environ.get("DEDUPE","0") == "1", "note": "recall_at_10 is distance-based (ANN hit within the exact k-th distance), id_recall_at_10 is strict id overlap and collapses on duplicate-heavy corpora; latency measured inside plpgsql on the throwaway database; exact truth by sequential scan; the query vector itself is excluded", "results": results}
json.dump(payload, open(out, "w"), indent=2)
print(f"{'config':26} {'recall@10':>9} {'p50 ms':>8} {'p95 ms':>8} {'build s':>8}  size")
for r in results:
    print(f"{r['config']:26} {r['recall_at_10']:9.3f} {r['p50_ms']:8.2f} {r['p95_ms']:8.2f} {str(r['build_s']):>8}  {r['index_size']}")
print(f"written {out}")
PY
"$PSQL" "$ADMIN" -X -At -c "DROP DATABASE IF EXISTS $DB" >/dev/null && echo "throwaway database dropped"
