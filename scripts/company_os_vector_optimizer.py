#!/usr/bin/env python3
"""Tenant-scoped vector snapshot and proposal-only configuration selector.

PostgreSQL remains authoritative. Parquet contains only memory identifiers and
vectors for offline measurement; a selected candidate is never applied by this
tool. Candidate builders (pgvector, OpenSearch, or another derived search sink)
must report measurements bound to the exact snapshot and query-set digests.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import stat
import struct
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, Iterable, Iterator, List, Mapping, Optional, Sequence, Tuple
from uuid import UUID


CONFIG_SCHEMA = "hsm.company_os.vector_optimizer_config.v1"
MEASUREMENTS_SCHEMA = "hsm.company_os.vector_optimizer_measurements.v1"
REPORT_SCHEMA = "hsm.company_os.vector_optimizer_report.v1"
MANIFEST_SCHEMA = "hsm.company_os.vector_parquet_manifest.v1"
SHA256_PATTERN = re.compile(r"^sha256:[0-9a-f]{64}$")


class VectorOptimizerError(ValueError):
    pass


def fail(message: str) -> None:
    raise VectorOptimizerError(message)


def require_record(value: Any, path: str) -> Mapping[str, Any]:
    if not isinstance(value, dict):
        fail(f"{path} must be an object")
    return value


def require_text(value: Any, path: str) -> str:
    if not isinstance(value, str) or not value.strip():
        fail(f"{path} must be a non-empty string")
    return value.strip()


def require_number(
    value: Any,
    path: str,
    *,
    minimum: float = 0,
    maximum: float = math.inf,
    integer: bool = False,
    nullable: bool = False,
) -> Optional[float]:
    if value is None and nullable:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        fail(f"{path} must be a finite number")
    if integer and not isinstance(value, int):
        fail(f"{path} must be an integer")
    if value < minimum or value > maximum:
        fail(f"{path} must be between {minimum} and {maximum}")
    return value


def canonical_json(value: Any) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def digest_json(value: Any) -> str:
    return "sha256:" + hashlib.sha256(canonical_json(value).encode("utf-8")).hexdigest()


def require_sha256(value: Any, path: str) -> str:
    digest = require_text(value, path)
    if not SHA256_PATTERN.fullmatch(digest):
        fail(f"{path} must be a lowercase sha256 digest")
    return digest


def validate_config(config_value: Any) -> Mapping[str, Any]:
    config = require_record(config_value, "config")
    if config.get("schema") != CONFIG_SCHEMA:
        fail(f"config.schema must be {CONFIG_SCHEMA}")
    require_text(config.get("optimizer_id"), "config.optimizer_id")
    require_text(config.get("as_of"), "config.as_of")

    authority = require_record(config.get("authority"), "config.authority")
    if authority.get("canonical_store") != "postgres":
        fail("config.authority.canonical_store must be postgres")
    if authority.get("parquet_role") != "tenant_scoped_offline_projection":
        fail("config.authority.parquet_role must be tenant_scoped_offline_projection")
    if authority.get("search_sink_role") != "derived_candidate_index":
        fail("config.authority.search_sink_role must be derived_candidate_index")
    if authority.get("apply_mode") != "proposal_only":
        fail("config.authority.apply_mode must be proposal_only")

    requirements = require_record(config.get("requirements"), "config.requirements")
    require_number(requirements.get("min_embedding_coverage"), "requirements.min_embedding_coverage", maximum=1)
    require_number(requirements.get("min_query_count"), "requirements.min_query_count", minimum=1, integer=True)
    require_number(
        requirements.get("min_ann_recall_at_10"),
        "requirements.min_ann_recall_at_10",
        maximum=1,
        nullable=True,
    )
    require_number(
        requirements.get("min_retrieval_recall_at_10"),
        "requirements.min_retrieval_recall_at_10",
        maximum=1,
    )
    require_number(
        requirements.get("min_retrieval_hit_at_10"),
        "requirements.min_retrieval_hit_at_10",
        maximum=1,
    )
    for key in ("max_p95_latency_ms", "max_index_bytes", "max_build_seconds"):
        require_number(requirements.get(key), f"requirements.{key}", nullable=True)

    selection = require_record(config.get("selection"), "config.selection")
    expected_order = [
        "index_bytes_asc",
        "p95_latency_ms_asc",
        "build_seconds_asc",
        "recall_at_10_desc",
        "candidate_id_asc",
    ]
    if selection.get("rank_by") != expected_order:
        fail("config.selection.rank_by must use the deterministic v1 ordering")

    evidence = require_record(config.get("evidence"), "config.evidence")
    require_text(evidence.get("state"), "config.evidence.state")
    if not isinstance(evidence.get("sources"), list) or not evidence["sources"]:
        fail("config.evidence.sources must be non-empty")
    if not isinstance(evidence.get("caveats"), list) or not evidence["caveats"]:
        fail("config.evidence.caveats must be non-empty")
    return config


def parse_vector(value: Any) -> List[float]:
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped.startswith("[") or not stripped.endswith("]"):
            fail("database vector text must be bracketed")
        values = [] if stripped == "[]" else stripped[1:-1].split(",")
        vector = [float(item) for item in values]
    elif isinstance(value, (list, tuple)):
        vector = [float(item) for item in value]
    else:
        fail("embedding must be vector text or a numeric sequence")
    if not vector or any(not math.isfinite(item) for item in vector):
        fail("embedding must contain finite values")
    return vector


def _atomic_json(path: Path, payload: Mapping[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    handle = tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=path.parent, delete=False)
    temp_path = Path(handle.name)
    try:
        with handle:
            json.dump(payload, handle, indent=2, sort_keys=True)
            handle.write("\n")
        os.chmod(temp_path, stat.S_IRUSR | stat.S_IWUSR)
        os.replace(temp_path, path)
    finally:
        if temp_path.exists():
            temp_path.unlink()


def write_parquet_snapshot(
    rows: Iterable[Tuple[Any, Any, Any]],
    *,
    output_path: Path,
    company_id: str,
    total_row_count: int,
    embedded_row_count: int,
    snapshot_at: str,
    batch_size: int = 1024,
) -> Mapping[str, Any]:
    try:
        import pyarrow as pa
        import pyarrow.parquet as pq
    except ImportError as error:
        fail(f"Parquet export requires pyarrow: {error}")

    company_id = str(UUID(company_id))
    if total_row_count < 1 or embedded_row_count < 1 or embedded_row_count > total_row_count:
        fail("snapshot row counts are inconsistent")
    if batch_size < 1:
        fail("batch_size must be positive")
    output_path = output_path.resolve()
    output_path.parent.mkdir(parents=True, exist_ok=True)

    iterator = iter(rows)
    row_count = 0
    dimensions: Optional[int] = None
    source_hash = hashlib.sha256()
    writer = None
    temp_handle = tempfile.NamedTemporaryFile(dir=output_path.parent, delete=False)
    temp_path = Path(temp_handle.name)
    temp_handle.close()

    def batches() -> Iterator[List[Tuple[Any, Any, Any]]]:
        batch: List[Tuple[Any, Any, Any]] = []
        for row in iterator:
            batch.append(row)
            if len(batch) >= batch_size:
                yield batch
                batch = []
        if batch:
            yield batch

    try:
        for batch in batches():
            ids: List[str] = []
            vectors: List[List[float]] = []
            updated_values: List[datetime] = []
            for raw_id, raw_vector, raw_updated_at in batch:
                memory_id = str(UUID(str(raw_id)))
                vector = parse_vector(raw_vector)
                if dimensions is None:
                    dimensions = len(vector)
                if len(vector) != dimensions:
                    fail(f"embedding dimension drift: expected {dimensions}, got {len(vector)}")
                if isinstance(raw_updated_at, str):
                    updated_at = datetime.fromisoformat(raw_updated_at.replace("Z", "+00:00"))
                elif isinstance(raw_updated_at, datetime):
                    updated_at = raw_updated_at
                else:
                    fail("updated_at must be an ISO timestamp or datetime")
                if updated_at.tzinfo is None:
                    updated_at = updated_at.replace(tzinfo=timezone.utc)
                updated_at = updated_at.astimezone(timezone.utc)
                ids.append(memory_id)
                vectors.append(vector)
                updated_values.append(updated_at)
                source_hash.update(memory_id.encode("ascii"))
                source_hash.update(b"\0")
                for item in vector:
                    source_hash.update(struct.pack("<f", item))
                source_hash.update(b"\0" + updated_at.isoformat().encode("ascii") + b"\n")

            assert dimensions is not None
            schema = pa.schema(
                [
                    pa.field("memory_id", pa.string(), nullable=False),
                    pa.field("embedding", pa.list_(pa.float32(), dimensions), nullable=False),
                    pa.field("updated_at", pa.timestamp("us", tz="UTC"), nullable=False),
                ],
                metadata={
                    b"hsm.schema": MANIFEST_SCHEMA.encode("ascii"),
                    b"hsm.authority": b"derived_projection",
                    b"hsm.company_id": company_id.encode("ascii"),
                },
            )
            table = pa.Table.from_arrays(
                [
                    pa.array(ids, type=pa.string()),
                    pa.array(vectors, type=pa.list_(pa.float32(), dimensions)),
                    pa.array(updated_values, type=pa.timestamp("us", tz="UTC")),
                ],
                schema=schema,
            )
            if writer is None:
                writer = pq.ParquetWriter(temp_path, schema, compression="zstd")
            writer.write_table(table)
            row_count += len(batch)
        if writer is None or dimensions is None:
            fail("no embedded rows were available for export")
        writer.close()
        writer = None
        if row_count != embedded_row_count:
            fail(f"exported {row_count} rows but inventory reported {embedded_row_count}")
        os.chmod(temp_path, stat.S_IRUSR | stat.S_IWUSR)
        os.replace(temp_path, output_path)
    finally:
        if writer is not None:
            writer.close()
        if temp_path.exists():
            temp_path.unlink()

    parquet_sha256 = "sha256:" + hashlib.sha256(output_path.read_bytes()).hexdigest()
    manifest = {
        "schema": MANIFEST_SCHEMA,
        "authority": {
            "canonical_store": "postgres",
            "role": "tenant_scoped_offline_projection",
            "contains_raw_text": False,
            "candidate_ids_require_postgres_reauthorization": True,
        },
        "company_id": company_id,
        "snapshot_at": snapshot_at,
        "total_row_count": total_row_count,
        "embedded_row_count": embedded_row_count,
        "embedding_coverage": round(embedded_row_count / total_row_count, 6),
        "exported_row_count": row_count,
        "dimensions": dimensions,
        "columns": ["memory_id", "embedding", "updated_at"],
        "source_rows_sha256": "sha256:" + source_hash.hexdigest(),
        "parquet": {
            "path": str(output_path),
            "sha256": parquet_sha256,
            "bytes": output_path.stat().st_size,
            "compression": "zstd",
        },
    }
    _atomic_json(output_path.with_suffix(output_path.suffix + ".manifest.json"), manifest)
    return manifest


def inventory_company_vectors(connection: Any, company_id: str) -> Mapping[str, Any]:
    company_id = str(UUID(company_id))
    with connection.cursor() as cursor:
        cursor.execute(
            """
            SELECT count(*)::bigint,
                   count(embedding_vec)::bigint,
                   min(updated_at),
                   max(updated_at),
                   transaction_timestamp()
              FROM company_memory_entries
             WHERE company_id = %s
               AND is_latest = true
            """,
            (company_id,),
        )
        total, embedded, oldest, newest, snapshot_at = cursor.fetchone()
    total = int(total)
    embedded = int(embedded)
    return {
        "company_id": company_id,
        "total_row_count": total,
        "embedded_row_count": embedded,
        "embedding_coverage": round(embedded / total, 6) if total else 0,
        "oldest_updated_at": oldest.isoformat() if oldest else None,
        "newest_updated_at": newest.isoformat() if newest else None,
        "snapshot_at": snapshot_at.isoformat(),
    }


def connect_read_only(database_url: str) -> Any:
    try:
        import psycopg2
    except ImportError as error:
        fail(f"PostgreSQL inventory/export requires psycopg2: {error}")
    connection = psycopg2.connect(database_url, application_name="company_os_vector_optimizer")
    connection.set_session(readonly=True, autocommit=False, isolation_level="REPEATABLE READ")
    return connection


def export_company_vectors(database_url: str, company_id: str, output_path: Path, batch_size: int) -> Mapping[str, Any]:
    connection = connect_read_only(database_url)
    try:
        inventory = inventory_company_vectors(connection, company_id)
        cursor = connection.cursor(name="company_os_vector_export")
        cursor.itersize = batch_size
        cursor.execute(
            """
            SELECT id::text, embedding_vec::text, updated_at
              FROM company_memory_entries
             WHERE company_id = %s
               AND is_latest = true
               AND embedding_vec IS NOT NULL
             ORDER BY id
            """,
            (str(UUID(company_id)),),
        )
        manifest = write_parquet_snapshot(
            cursor,
            output_path=output_path,
            company_id=company_id,
            total_row_count=inventory["total_row_count"],
            embedded_row_count=inventory["embedded_row_count"],
            snapshot_at=inventory["snapshot_at"],
            batch_size=batch_size,
        )
        connection.rollback()
        return manifest
    finally:
        connection.close()


def _candidate(value: Any, index: int, dataset_sha256: str) -> Dict[str, Any]:
    candidate = dict(require_record(value, f"candidates[{index}]"))
    candidate_id = require_text(candidate.get("candidate_id"), f"candidates[{index}].candidate_id")
    require_text(candidate.get("engine"), f"candidates[{index}].engine")
    if candidate.get("dataset_sha256") != dataset_sha256:
        fail(f"candidate {candidate_id} is not bound to the supplied Parquet snapshot")
    require_text(candidate.get("query_set_sha256"), f"candidates[{index}].query_set_sha256")
    require_number(candidate.get("query_count"), f"candidates[{index}].query_count", minimum=1, integer=True)
    for key in ("ann_recall_at_10", "retrieval_recall_at_10", "retrieval_hit_at_10"):
        require_number(candidate.get(key), f"candidates[{index}].{key}", maximum=1)
    for key in ("p95_latency_ms", "index_bytes", "build_seconds"):
        require_number(candidate.get(key), f"candidates[{index}].{key}")
    require_record(candidate.get("parameters"), f"candidates[{index}].parameters")
    return candidate


def _dominates(left: Mapping[str, Any], right: Mapping[str, Any]) -> bool:
    left_values = (
        left["ann_recall_at_10"], left["retrieval_recall_at_10"],
        left["retrieval_hit_at_10"], -left["p95_latency_ms"],
        -left["index_bytes"], -left["build_seconds"],
    )
    right_values = (
        right["ann_recall_at_10"], right["retrieval_recall_at_10"],
        right["retrieval_hit_at_10"], -right["p95_latency_ms"],
        -right["index_bytes"], -right["build_seconds"],
    )
    return all(a >= b for a, b in zip(left_values, right_values)) and any(
        a > b for a, b in zip(left_values, right_values)
    )


def evaluate_vector_optimizer(config_value: Any, measurements_value: Any) -> Mapping[str, Any]:
    config = validate_config(config_value)
    measurements = require_record(measurements_value, "measurements")
    if measurements.get("schema") != MEASUREMENTS_SCHEMA:
        fail(f"measurements.schema must be {MEASUREMENTS_SCHEMA}")
    inventory = require_record(measurements.get("inventory"), "measurements.inventory")
    total = int(require_number(inventory.get("total_row_count"), "inventory.total_row_count", minimum=1, integer=True))
    embedded = int(require_number(inventory.get("embedded_row_count"), "inventory.embedded_row_count", integer=True))
    if embedded > total:
        fail("inventory.embedded_row_count cannot exceed total_row_count")
    coverage = embedded / total

    dataset = require_record(measurements.get("dataset"), "measurements.dataset")
    if dataset.get("format") != "parquet":
        fail("measurements.dataset.format must be parquet")
    dataset_sha256 = require_sha256(dataset.get("sha256"), "measurements.dataset.sha256")
    if int(require_number(dataset.get("row_count"), "measurements.dataset.row_count", minimum=1, integer=True)) != embedded:
        fail("measurements.dataset.row_count must equal inventory.embedded_row_count")

    raw_candidates = measurements.get("candidates")
    if not isinstance(raw_candidates, list) or not raw_candidates:
        fail("measurements.candidates must be non-empty")
    candidates = [_candidate(value, index, dataset_sha256) for index, value in enumerate(raw_candidates)]
    ids = [candidate["candidate_id"] for candidate in candidates]
    if len(ids) != len(set(ids)):
        fail("candidate ids must be unique")
    query_digests = {
        require_sha256(candidate["query_set_sha256"], f"candidate {candidate['candidate_id']}.query_set_sha256")
        for candidate in candidates
    }
    if len(query_digests) != 1:
        fail("all candidates must use the same query-set digest")

    requirements = config["requirements"]
    blockers: List[str] = []
    if coverage < requirements["min_embedding_coverage"]:
        blockers.append("embedding_coverage_below_floor")
    if requirements["min_ann_recall_at_10"] is None:
        blockers.append("ann_recall_requirement_unset")
    if requirements["max_p95_latency_ms"] is None:
        blockers.append("latency_requirement_unset")

    assessments = []
    eligible = []
    for candidate in candidates:
        reasons = []
        if candidate["query_count"] < requirements["min_query_count"]:
            reasons.append("query_count_below_floor")
        if (
            requirements["min_ann_recall_at_10"] is not None
            and candidate["ann_recall_at_10"] < requirements["min_ann_recall_at_10"]
        ):
            reasons.append("ann_recall_at_10_below_floor")
        if candidate["retrieval_recall_at_10"] < requirements["min_retrieval_recall_at_10"]:
            reasons.append("retrieval_recall_at_10_below_floor")
        if candidate["retrieval_hit_at_10"] < requirements["min_retrieval_hit_at_10"]:
            reasons.append("retrieval_hit_at_10_below_floor")
        if requirements["max_p95_latency_ms"] is not None and candidate["p95_latency_ms"] > requirements["max_p95_latency_ms"]:
            reasons.append("p95_latency_above_ceiling")
        if requirements["max_index_bytes"] is not None and candidate["index_bytes"] > requirements["max_index_bytes"]:
            reasons.append("index_bytes_above_ceiling")
        if requirements["max_build_seconds"] is not None and candidate["build_seconds"] > requirements["max_build_seconds"]:
            reasons.append("build_seconds_above_ceiling")
        assessment = {
            "candidate_id": candidate["candidate_id"],
            "eligible": not reasons,
            "reasons": reasons,
        }
        assessments.append(assessment)
        if not reasons:
            eligible.append(candidate)

    frontier = [
        candidate for candidate in candidates
        if not any(_dominates(other, candidate) for other in candidates if other is not candidate)
    ]
    frontier.sort(key=lambda item: item["candidate_id"])

    selected = None
    if not blockers and eligible:
        selected = min(
            eligible,
            key=lambda item: (
                item["index_bytes"], item["p95_latency_ms"], item["build_seconds"],
                -item["ann_recall_at_10"], -item["retrieval_recall_at_10"],
                item["candidate_id"],
            ),
        )
    if blockers:
        status_value = "measurement_blocked"
    elif selected is None:
        status_value = "no_eligible_candidate"
    else:
        status_value = "recommendation_ready"

    return {
        "schema": REPORT_SCHEMA,
        "optimizer_id": config["optimizer_id"],
        "config_sha256": digest_json(config),
        "status": status_value,
        "authority": {
            "apply_mode": "proposal_only",
            "canonical_store": "postgres",
            "automatic_index_changes": False,
            "candidate_ids_require_postgres_reauthorization": True,
        },
        "inventory": {
            "total_row_count": total,
            "embedded_row_count": embedded,
            "embedding_coverage": round(coverage, 6),
        },
        "dataset_sha256": dataset_sha256,
        "query_set_sha256": next(iter(query_digests)),
        "blockers": blockers,
        "candidate_assessments": assessments,
        "pareto_candidate_ids": [candidate["candidate_id"] for candidate in frontier],
        "recommendation": None if selected is None else {
            "candidate_id": selected["candidate_id"],
            "engine": selected["engine"],
            "parameters": selected["parameters"],
            "reason": "lowest measured index bytes among candidates meeting all approved floors and ceilings",
        },
    }


def _read_json(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def _database_url(env_name: str) -> str:
    value = os.environ.get(env_name, "").strip()
    if not value:
        fail(f"{env_name} is required")
    return value


def main(argv: Optional[Sequence[str]] = None) -> int:
    root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    inventory_parser = subparsers.add_parser("inventory", help="read one tenant's vector coverage")
    inventory_parser.add_argument("--company-id", required=True)
    inventory_parser.add_argument("--database-url-env", default="HSM_COMPANY_OS_DATABASE_URL")

    export_parser = subparsers.add_parser("export-parquet", help="write a tenant-scoped id+vector projection")
    export_parser.add_argument("--company-id", required=True)
    export_parser.add_argument("--out", type=Path, required=True)
    export_parser.add_argument("--batch-size", type=int, default=1024)
    export_parser.add_argument("--database-url-env", default="HSM_COMPANY_OS_DATABASE_URL")

    evaluate_parser = subparsers.add_parser("evaluate", help="select a measured candidate without applying it")
    evaluate_parser.add_argument("--config", type=Path, default=root / "config/company-os-vector-optimizer.v1.json")
    evaluate_parser.add_argument("--measurements", type=Path, required=True)
    evaluate_parser.add_argument("--out", type=Path)

    args = parser.parse_args(argv)
    if args.command == "inventory":
        connection = connect_read_only(_database_url(args.database_url_env))
        try:
            payload = inventory_company_vectors(connection, args.company_id)
            connection.rollback()
        finally:
            connection.close()
    elif args.command == "export-parquet":
        payload = export_company_vectors(
            _database_url(args.database_url_env), args.company_id, args.out, args.batch_size
        )
    else:
        payload = evaluate_vector_optimizer(_read_json(args.config), _read_json(args.measurements))
        if args.out:
            _atomic_json(args.out, payload)

    print(json.dumps(payload, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (VectorOptimizerError, OSError, json.JSONDecodeError) as error:
        print(f"vector optimizer: {error}", file=sys.stderr)
        raise SystemExit(2)
