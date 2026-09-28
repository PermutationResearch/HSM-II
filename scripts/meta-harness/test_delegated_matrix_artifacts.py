"""Observable contracts for the governed child matrix handoff."""

from __future__ import annotations

import asyncio
import argparse
import base64
import hashlib
import io
import json
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import delegated_matrix_artifacts as transfer  # noqa: E402

COMPANY = "50000000-0000-4000-8000-000000000001"
TASK = "20000000-0000-4000-8000-000000000002"
RUN = "10000000-0000-4000-8000-000000000002"
INPUT = "a" * 64


def make_matrix(root: Path, mode: str = "cascaded") -> Path:
    artifacts = root / "case.artifacts"
    artifacts.mkdir(exist_ok=True)
    files = {
        "scenario.json": b'{"case_id":"case-1","audio_fixture":"call.wav"}',
        "audio.wav": b"audio bytes",
        "result.json": b'{"score":0.9,"finalized":true}',
        "trace.ndjson": b'{"type":"done"}\n',
    }
    for name, raw in files.items():
        (artifacts / name).write_bytes(raw)
    def ref(name: str) -> dict[str, str]:
        return {"path": f"case.artifacts/{name}", "sha256": hashlib.sha256(files[name]).hexdigest()}
    matrix = {
        "schema_version": "hsm.company_os.voice_eval_matrix.v1",
        "candidate_id": "candidate-1", "runtime_mode": mode,
        "scenarios": [{"scenario_id": "case-1", "scenario_artifact": ref("scenario.json"),
                       "audio_fixture_artifact": ref("audio.wav"), "result_artifact": ref("result.json"),
                       "trace_artifact": ref("trace.ndjson")}],
    }
    path = root / f"{mode}.json"
    path.write_text(json.dumps(matrix), encoding="utf-8")
    return path


class MatrixTransferTests(unittest.TestCase):
    def test_bundle_round_trip_copies_exact_referenced_files(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            matrix = make_matrix(root)
            bundle, manifest = transfer.build_bundle(matrix, company_id=COMPANY, task_id=TASK,
                                                     run_id=RUN, input_sha256=INPUT)
            destination = root / "imported"
            observed = transfer.unpack_bundle(bundle, destination, {
                "company_id": COMPANY, "task_id": TASK, "run_id": RUN,
                "input_sha256": INPUT, "candidate_id": "candidate-1",
                "runtime_mode": "cascaded", "matrix_sha256": manifest["matrix_sha256"],
            })
            self.assertEqual(observed, manifest)
            self.assertEqual((destination / "matrix.json").read_bytes(), matrix.read_bytes())
            self.assertEqual((destination / "case.artifacts/audio.wav").read_bytes(), b"audio bytes")

    def test_bundle_refuses_tampered_result_and_archive_traversal(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            matrix = make_matrix(root)
            (root / "case.artifacts/result.json").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "digest differs"):
                transfer.build_bundle(matrix, company_id=COMPANY, task_id=TASK, run_id=RUN, input_sha256=INPUT)

            manifest = {"schema": transfer.SCHEMA, "company_id": COMPANY, "task_id": TASK,
                        "run_id": RUN, "input_sha256": INPUT, "candidate_id": "candidate-1",
                        "runtime_mode": "cascaded", "matrix_sha256": transfer.digest(b"matrix"),
                        "files": {"matrix.json": transfer.digest(b"matrix"), "../escape": transfer.digest(b"escape")}}
            buffer = io.BytesIO()
            with zipfile.ZipFile(buffer, "w") as archive:
                archive.writestr("manifest.json", json.dumps(manifest))
                archive.writestr("matrix.json", b"matrix")
                archive.writestr("../escape", b"escape")
            with self.assertRaisesRegex(ValueError, "unsafe path"):
                transfer.unpack_bundle(buffer.getvalue(), root / "imported", {
                    "company_id": COMPANY, "task_id": TASK, "run_id": RUN,
                    "input_sha256": INPUT, "candidate_id": "candidate-1",
                    "runtime_mode": "cascaded", "matrix_sha256": transfer.digest(b"matrix"),
                })
            self.assertFalse((root / "escape").exists())

            oversized = io.BytesIO()
            with zipfile.ZipFile(oversized, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                archive.writestr("manifest.json", b" " * (64 * 1024 + 1))
                archive.writestr("matrix.json", b"matrix")
            with self.assertRaisesRegex(ValueError, "manifest exceeds"):
                transfer.unpack_bundle(oversized.getvalue(), root / "imported", {})

    def test_parent_fetches_only_blob_indexed_to_exact_child_run(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            bundles = {}
            runtimes = {}
            rows = []
            for index, mode in enumerate(transfer.MODES, start=1):
                matrix = make_matrix(root, mode)
                bundle, manifest = transfer.build_bundle(matrix, company_id=COMPANY, task_id=TASK,
                                                         run_id=RUN, input_sha256=INPUT)
                artifact_id = f"30000000-0000-4000-8000-{index:012d}"
                bundles[artifact_id] = bundle
                runtimes[mode] = {"bundle_artifact_id": artifact_id, "bundle_sha256": transfer.digest(bundle),
                                  "matrix_sha256": manifest["matrix_sha256"],
                                  "matrix_artifact": {"path": f"delegated-matrices/{mode}/matrix.json",
                                                      "sha256": manifest["matrix_sha256"]}}
                rows.append({"id": artifact_id, "company_id": COMPANY, "task_id": TASK,
                             "run_id": RUN, "artifact_type": transfer.ARTIFACT_TYPE,
                             "metadata": {"content_digest": f"sha256:{transfer.digest(bundle)}"}})
            summary = json.dumps({"evidence": {"runtimes": runtimes}})
            report = {"candidate_id": "candidate-1", "input_sha256": INPUT, "children": [{
                "role": "simulator", "summary": summary,
                "receipt": {"run_id": RUN, "task_id": TASK, "summary": summary},
            }]}
            authority = {"company_id": COMPANY, "child_runs": {RUN: {"run": {"summary": summary}}}}
            index = {"artifacts": rows}
            queried_artifacts = []

            class Response:
                def __init__(self, *, body=None, content=b""):
                    self.body, self.content = body, content
                def raise_for_status(self):
                    return None
                def json(self):
                    return self.body

            class Client:
                def __init__(self, **_kwargs):
                    pass
                async def __aenter__(self):
                    return self
                async def __aexit__(self, *_args):
                    return None
                async def get(self, url, **kwargs):
                    if url.endswith("/blob-artifacts"):
                        artifact_id = kwargs["params"]["artifact_id"]
                        queried_artifacts.append(artifact_id)
                        return Response(body={"artifacts": [row for row in index["artifacts"] if row["id"] == artifact_id]})
                    return Response(content=bundles[url.split("/")[-2]])

            with patch.object(transfer.httpx, "AsyncClient", Client), patch.object(transfer, "auth_headers", return_value={}):
                receipt = asyncio.run(transfer.materialize_report(report, authority=authority, candidate_dir=root,
                                                                  api_base="http://company-os.test"))
                self.assertEqual(set(receipt["runtimes"]), set(transfer.MODES))
                self.assertEqual(set(queried_artifacts), set(bundles))
                self.assertTrue((root / "delegated-matrices/cascaded/matrix.json").is_file())
                self.assertTrue((root / "delegated-matrices/speech_to_speech/matrix.json").is_file())
                rows[0]["run_id"] = "10000000-0000-4000-8000-000000000099"
                with self.assertRaisesRegex(ValueError, "does not belong to the child run"):
                    asyncio.run(transfer.materialize_report(report, authority=authority, candidate_dir=root / "other",
                                                            api_base="http://company-os.test"))

    def test_child_upload_binds_blob_to_its_running_task_and_run(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            matrix = make_matrix(root)
            posts = []

            class Response:
                def __init__(self, value):
                    self.value = value
                def raise_for_status(self):
                    return None
                def json(self):
                    return self.value

            class Client:
                def __init__(self, **_kwargs):
                    pass
                async def __aenter__(self):
                    return self
                async def __aexit__(self, *_args):
                    return None
                async def get(self, _url, **_kwargs):
                    return Response({"runs": [{"id": RUN}]})
                async def post(self, _url, *, json):
                    posts.append(json)
                    raw = base64.b64decode(json["body_base64"])
                    return Response({"artifact_type": transfer.ARTIFACT_TYPE,
                                     "content_digest": "sha256:" + transfer.digest(raw),
                                     "artifact_id": "30000000-0000-4000-8000-000000000001"})

            args = argparse.Namespace(matrix=matrix, runtime_mode="cascaded", candidate_id="candidate-1",
                                      company_id=COMPANY, task_id=TASK, run_id="", input_sha256=INPUT,
                                      api_base="http://company-os.test")
            with patch.object(transfer.httpx, "AsyncClient", Client), patch.object(transfer, "auth_headers", return_value={}):
                receipt = asyncio.run(transfer._publish(args))
            self.assertEqual(posts[0]["task_id"], TASK)
            self.assertEqual(posts[0]["run_id"], RUN)
            self.assertEqual(receipt["matrix_artifact"]["path"], "delegated-matrices/cascaded/matrix.json")


if __name__ == "__main__":
    unittest.main()
