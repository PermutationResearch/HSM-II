#!/usr/bin/env python3
"""Transfer a child voice matrix through Company OS's governed blob store.

The upload is bound to the child task and run. The parent reads the tenant
artifact index, fetches digest-verified bytes, and materializes only the files
named by the archive manifest beneath its candidate directory.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
import re
import sys
import tempfile
import zipfile
from pathlib import Path
from typing import Any

import httpx

SCHEMA = "hsm.company_os.delegated_matrix_bundle.v1"
ARTIFACT_TYPE = "company_os_voice_matrix_bundle"
MODES = ("speech_to_speech", "cascaded")
MAX_BUNDLE_BYTES = 16 * 1024 * 1024
MAX_FILE_BYTES = 12 * 1024 * 1024
SHA_RE = re.compile(r"[0-9a-f]{64}")
UUID_RE = re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-5][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}")


def digest(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def auth_headers() -> dict[str, str]:
    bearer = (os.environ.get("HSM_COMPANY_API_BEARER") or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN") or "").strip()
    principal = (os.environ.get("HSM_COMPANY_PRINCIPAL_TOKEN") or os.environ.get("HSM_PRINCIPAL_TOKEN") or "").strip()
    if not bearer or not principal:
        raise ValueError("artifact transfer needs a Company OS API bearer and principal token")
    return {"Authorization": f"Bearer {bearer}", "x-hsm-principal-token": principal}


def _relative_file(root: Path, raw_path: Any) -> tuple[str, bytes]:
    if not isinstance(raw_path, str) or not raw_path:
        raise ValueError("matrix artifact reference lacks a path")
    relative = Path(raw_path)
    if relative.is_absolute() or ".." in relative.parts or relative.as_posix() != raw_path:
        raise ValueError("matrix artifact path must be relative and normalized")
    cursor = root
    for part in relative.parts:
        cursor = cursor / part
        if cursor.is_symlink():
            raise ValueError("matrix artifact path contains a symlink")
    resolved = cursor.resolve(strict=True)
    if not resolved.is_file() or not resolved.is_relative_to(root.resolve(strict=True)):
        raise ValueError("matrix artifact path escapes its matrix directory")
    if resolved.stat().st_size > MAX_FILE_BYTES:
        raise ValueError("matrix artifact file exceeds the transfer limit")
    return raw_path, resolved.read_bytes()


def build_bundle(
    matrix_path: Path, *, company_id: str, task_id: str, run_id: str, input_sha256: str,
) -> tuple[bytes, dict[str, Any]]:
    if matrix_path.is_symlink() or not matrix_path.is_file():
        raise ValueError("matrix must be a regular non-symlink file")
    raw_matrix = matrix_path.read_bytes()
    if len(raw_matrix) > MAX_FILE_BYTES:
        raise ValueError("matrix exceeds the transfer limit")
    matrix = json.loads(raw_matrix)
    if not isinstance(matrix, dict) or matrix.get("runtime_mode") not in MODES or not isinstance(matrix.get("scenarios"), list):
        raise ValueError("matrix has no supported runtime or scenarios")
    if not SHA_RE.fullmatch(input_sha256):
        raise ValueError("input digest must be lowercase SHA-256")
    files: dict[str, bytes] = {"matrix.json": raw_matrix}
    root = matrix_path.parent
    for row in matrix["scenarios"]:
        if not isinstance(row, dict):
            raise ValueError("matrix scenario row must be an object")
        for field in ("scenario_artifact", "audio_fixture_artifact", "result_artifact", "trace_artifact"):
            reference = row.get(field)
            if reference is None and field == "audio_fixture_artifact":
                continue
            if not isinstance(reference, dict) or not SHA_RE.fullmatch(str(reference.get("sha256", ""))):
                raise ValueError(f"matrix {field} reference is missing or invalid")
            name, raw = _relative_file(root, reference.get("path"))
            if digest(raw) != reference["sha256"]:
                raise ValueError(f"matrix {field} digest differs from file bytes")
            if name in files and files[name] != raw:
                raise ValueError("matrix references conflicting files at one path")
            files[name] = raw
    manifest = {
        "schema": SCHEMA,
        "company_id": company_id,
        "task_id": task_id,
        "run_id": run_id,
        "input_sha256": input_sha256,
        "candidate_id": matrix.get("candidate_id"),
        "runtime_mode": matrix["runtime_mode"],
        "matrix_sha256": digest(raw_matrix),
        "files": {name: digest(raw) for name, raw in sorted(files.items())},
    }
    if sum(map(len, files.values())) > MAX_BUNDLE_BYTES * 2:
        raise ValueError("voice matrix bundle expands beyond the transfer limit")
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        archive.writestr("manifest.json", json.dumps(manifest, sort_keys=True, separators=(",", ":")))
        for name, raw in sorted(files.items()):
            archive.writestr(name, raw)
    bundle = buffer.getvalue()
    if len(bundle) > MAX_BUNDLE_BYTES:
        raise ValueError("voice matrix bundle exceeds the Company OS blob limit")
    return bundle, manifest


def unpack_bundle(bundle: bytes, destination: Path, expected: dict[str, str]) -> dict[str, Any]:
    if len(bundle) > MAX_BUNDLE_BYTES:
        raise ValueError("voice matrix bundle exceeds the read limit")
    with zipfile.ZipFile(io.BytesIO(bundle)) as archive:
        names = archive.namelist()
        if len(names) > 1024 or len(names) != len(set(names)) or "manifest.json" not in names:
            raise ValueError("voice matrix bundle has missing or duplicate entries")
        manifest_info = archive.getinfo("manifest.json")
        if manifest_info.is_dir() or manifest_info.file_size > 64 * 1024:
            raise ValueError("voice matrix bundle manifest exceeds the limit")
        with archive.open(manifest_info) as stream:
            manifest_raw = stream.read(64 * 1024 + 1)
        if len(manifest_raw) > 64 * 1024:
            raise ValueError("voice matrix bundle manifest exceeds the limit")
        manifest = json.loads(manifest_raw)
        if not isinstance(manifest, dict) or manifest.get("schema") != SCHEMA:
            raise ValueError("voice matrix bundle manifest schema is invalid")
        for field, value in expected.items():
            if manifest.get(field) != value:
                raise ValueError(f"voice matrix bundle {field} differs from child receipt")
        files = manifest.get("files")
        if (not isinstance(files, dict) or set(names) != set(files) | {"manifest.json"}
            or "matrix.json" not in files or "bundle.zip" in files):
            raise ValueError("voice matrix bundle file inventory is invalid")
        if any(not isinstance(name, str) or not isinstance(sha, str) or not SHA_RE.fullmatch(sha)
               for name, sha in files.items()):
            raise ValueError("voice matrix bundle file digest is invalid")
        if destination.exists() or destination.is_symlink():
            raise ValueError("candidate matrix transfer destination already exists")
        with tempfile.TemporaryDirectory(prefix=".matrix-transfer-", dir=destination.parent) as temporary:
            staging = Path(temporary)
            archive_copy = staging / "bundle.zip"
            with archive_copy.open("xb") as stream:
                stream.write(bundle)
            archive_copy.chmod(0o600)
            total = 0
            for name, sha in files.items():
                path = Path(name)
                if path.is_absolute() or ".." in path.parts or path.as_posix() != name or name == "manifest.json":
                    raise ValueError("voice matrix bundle contains an unsafe path")
                info = archive.getinfo(name)
                if info.is_dir() or (info.external_attr >> 16) & 0o170000 == 0o120000 or info.file_size > MAX_FILE_BYTES:
                    raise ValueError("voice matrix bundle contains an unsafe file")
                total += info.file_size
                if total > MAX_BUNDLE_BYTES * 2:
                    raise ValueError("voice matrix bundle expands beyond the limit")
                with archive.open(info) as stream:
                    raw = stream.read(MAX_FILE_BYTES + 1)
                if len(raw) > MAX_FILE_BYTES:
                    raise ValueError("voice matrix bundle contains an oversized file")
                if digest(raw) != sha:
                    raise ValueError("voice matrix bundle file digest mismatch")
                target = staging / path
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as stream:
                    stream.write(raw)
                target.chmod(0o600)
            if manifest.get("matrix_sha256") != files["matrix.json"]:
                raise ValueError("voice matrix digest differs from bundle manifest")
            staging.rename(destination)
    return manifest


async def materialize_report(
    report: dict[str, Any], *, authority: dict[str, Any], candidate_dir: Path, api_base: str,
) -> dict[str, Any]:
    """Import only simulator-run blobs named by its authoritative child summary."""
    children = report.get("children")
    simulator = next((row for row in children if isinstance(row, dict) and row.get("role") == "simulator"), None) if isinstance(children, list) else None
    if not isinstance(simulator, dict) or not isinstance(simulator.get("receipt"), dict):
        raise ValueError("simulator child receipt is missing")
    receipt = simulator["receipt"]
    run_id, task_id = receipt.get("run_id"), receipt.get("task_id")
    child_run = authority.get("child_runs", {}).get(run_id)
    authoritative_summary = child_run.get("run", {}).get("summary") if isinstance(child_run, dict) else None
    if authoritative_summary != receipt.get("summary") or simulator.get("summary") != authoritative_summary:
        raise ValueError("simulator summary does not match the authoritative child run")
    summary = json.loads(authoritative_summary)
    evidence = summary.get("evidence") if isinstance(summary, dict) else None
    runtimes = evidence.get("runtimes") if isinstance(evidence, dict) else None
    if not isinstance(runtimes, dict) or set(runtimes) != set(MODES):
        raise ValueError("simulator summary lacks two runtime artifact references")
    company_id = authority.get("company_id")
    input_sha256 = report.get("input_sha256")
    headers = auth_headers()
    base = api_base.rstrip("/")
    transfer = {"schema": "hsm.company_os.delegated_matrix_transfer.v1", "company_id": company_id,
                "task_id": task_id, "run_id": run_id, "input_sha256": input_sha256, "runtimes": {}}
    async with httpx.AsyncClient(headers=headers, timeout=60.0) as client:
        for mode in MODES:
            item = runtimes[mode]
            if not isinstance(item, dict):
                raise ValueError(f"{mode} simulator evidence is invalid")
            artifact_id, bundle_sha = item.get("bundle_artifact_id"), item.get("bundle_sha256")
            matrix_sha = item.get("matrix_sha256")
            matrix_ref = item.get("matrix_artifact")
            if (not isinstance(artifact_id, str) or not UUID_RE.fullmatch(artifact_id)
                or not isinstance(bundle_sha, str) or not SHA_RE.fullmatch(bundle_sha)
                or not isinstance(matrix_sha, str) or not SHA_RE.fullmatch(matrix_sha)
                or not isinstance(matrix_ref, dict)
                or matrix_ref != {"path": f"delegated-matrices/{mode}/matrix.json", "sha256": matrix_sha}):
                raise ValueError(f"{mode} simulator bundle receipt is invalid")
            response = await client.get(f"{base}/api/company/companies/{company_id}/blob-artifacts",
                                        params={"artifact_type": ARTIFACT_TYPE, "artifact_id": artifact_id, "limit": 1})
            response.raise_for_status()
            indexed = response.json().get("artifacts")
            if not isinstance(indexed, list):
                raise ValueError("Company OS artifact index response is invalid")
            matches = [row for row in indexed if isinstance(row, dict) and row.get("id") == artifact_id]
            if len(matches) != 1:
                raise ValueError(f"{mode} bundle is absent from the tenant artifact index")
            row = matches[0]
            metadata = row.get("metadata") if isinstance(row.get("metadata"), dict) else {}
            if (row.get("company_id") != company_id or row.get("task_id") != task_id
                or row.get("run_id") != run_id or row.get("artifact_type") != ARTIFACT_TYPE
                or metadata.get("content_digest") != f"sha256:{bundle_sha}"):
                raise ValueError(f"{mode} bundle index does not belong to the child run")
            response = await client.get(f"{base}/api/company/companies/{company_id}/blob-artifacts/{artifact_id}/content")
            response.raise_for_status()
            raw = response.content
            if digest(raw) != bundle_sha:
                raise ValueError(f"{mode} bundle bytes differ from the child summary")
            destination = candidate_dir / "delegated-matrices" / mode
            destination.parent.mkdir(parents=True, exist_ok=True)
            manifest = unpack_bundle(raw, destination, {
                "company_id": company_id, "task_id": task_id, "run_id": run_id,
                "input_sha256": input_sha256, "candidate_id": report.get("candidate_id"),
                "runtime_mode": mode, "matrix_sha256": matrix_sha,
            })
            transfer["runtimes"][mode] = {
                "artifact_id": artifact_id, "bundle_sha256": bundle_sha,
                "matrix_sha256": matrix_sha, "files": manifest["files"],
                "blob_index": {key: row.get(key) for key in ("id", "company_id", "task_id", "run_id", "artifact_type")}
                | {"content_digest": row["metadata"]["content_digest"]},
            }
    return transfer


async def _publish(args: argparse.Namespace) -> dict[str, Any]:
    headers = auth_headers()
    base = args.api_base.rstrip("/")
    async with httpx.AsyncClient(headers=headers, timeout=120.0) as client:
        run_id = args.run_id
        if not run_id:
            response = await client.get(f"{base}/api/company/companies/{args.company_id}/agent-runs",
                                        params={"task_id": args.task_id, "status": "running", "limit": 2})
            response.raise_for_status()
            runs = response.json().get("runs")
            if not isinstance(runs, list) or len(runs) != 1 or not isinstance(runs[0].get("id"), str):
                raise ValueError("exactly one running child run is required for artifact upload")
            run_id = runs[0]["id"]
        bundle, manifest = build_bundle(args.matrix, company_id=args.company_id, task_id=args.task_id,
                                        run_id=run_id, input_sha256=args.input_sha256)
        if manifest["runtime_mode"] != args.runtime_mode or manifest["candidate_id"] != args.candidate_id:
            raise ValueError("matrix runtime or candidate differs from upload request")
        response = await client.post(f"{base}/api/company/blob-store", json={
            "company_id": args.company_id, "task_id": args.task_id, "run_id": run_id,
            "label": f"voice-matrix-{args.runtime_mode}", "artifact_type": ARTIFACT_TYPE,
            "body": "", "body_base64": base64.b64encode(bundle).decode("ascii"),
            "content_type": "application/zip",
            "metadata": {"input_sha256": args.input_sha256, "matrix_sha256": manifest["matrix_sha256"]},
        })
        response.raise_for_status()
        posted = response.json()
        if (posted.get("artifact_type") != ARTIFACT_TYPE or posted.get("content_digest") != f"sha256:{digest(bundle)}"
            or not isinstance(posted.get("artifact_id"), str)):
            raise ValueError("Company OS blob receipt differs from uploaded bundle")
        return {"bundle_artifact_id": posted["artifact_id"], "bundle_sha256": digest(bundle),
                "matrix_sha256": manifest["matrix_sha256"],
                "matrix_artifact": {"path": f"delegated-matrices/{args.runtime_mode}/matrix.json",
                                    "sha256": manifest["matrix_sha256"]}}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--matrix", required=True, type=Path)
    parser.add_argument("--runtime-mode", required=True, choices=MODES)
    parser.add_argument("--candidate-id", required=True)
    parser.add_argument("--company-id", required=True)
    parser.add_argument("--task-id", default=os.environ.get("HSM_COMPANY_TASK_ID", ""), required=False)
    parser.add_argument("--run-id", default="", help="defaults to the sole running run for --task-id")
    parser.add_argument("--input-sha256", required=True)
    parser.add_argument("--api-base", default=os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847"))
    args = parser.parse_args()
    try:
        if not args.task_id:
            raise ValueError("--task-id or HSM_COMPANY_TASK_ID is required")
        import asyncio
        print(json.dumps(asyncio.run(_publish(args)), sort_keys=True))
        return 0
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError, KeyError, zipfile.BadZipFile, httpx.HTTPError) as error:
        print(f"delegated_matrix_artifacts: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
