import importlib.util
import io
import json
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1] / "scripts"
sys.path.insert(0, str(SCRIPTS))
spec = importlib.util.spec_from_file_location("saved_work", SCRIPTS / "agent_me_saved_work.py")
saved = importlib.util.module_from_spec(spec)
spec.loader.exec_module(saved)


class SavedWorkTests(unittest.TestCase):
    def test_source_formats_preserve_swift_and_json_schema_but_exclude_credentials(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            root = repo / "skills/example"
            root.mkdir(parents=True)
            swift = "struct SavedFeature { let value = 42 }\n" * 100 + "// final Swift detail"
            schema = '{"type":"object","properties":{"summary":{"type":"string"}}}'
            (root / "Feature.swift").write_text(swift)
            (root / "schema.json").write_text(schema)
            for name in ("token.json", "tokens.json", "secrets.json"):
                (root / name).write_text('{"fixture":"must-exclude-credential-file"}')
            blob = home / ".omp/agent/blobs/example.json"
            blob.parent.mkdir(parents=True)
            blob.write_text('{"fixture":"must-not-inline-json-blob"}')
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        by_origin = {origin: record["events"][0]["content"] for record, origin in records}
        self.assertEqual(by_origin[str(root / "Feature.swift")], swift)
        self.assertEqual(by_origin[str(root / "schema.json")], schema)
        content = "\n".join(by_origin.values())
        self.assertNotIn("must-exclude-credential-file", content)
        self.assertNotIn("must-not-inline-json-blob", content)
        self.assertIn("not interpreted or OCRed", by_origin[str(blob)])

    def test_live_claude_tasks_and_memory_are_included(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            for name, content in (
                (".claude/tasks/run/task.json", '{"subject":"Saved live task"}'),
                (".claude/memory/MEMORY.md", "A saved global Claude note"),
            ):
                path = home / name
                path.parent.mkdir(parents=True)
                path.write_text(content)
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        content = "\n".join(event["content"] for record, _ in records for event in record["events"])
        self.assertIn("Saved live task", content)
        self.assertIn("A saved global Claude note", content)

    def test_known_dictation_roots_keep_transcriptions_and_catalogue_audio(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            roots = (
                home / ".codex/dictation-history",
                lacie / "AI-Agent-Data-Archive-2026-09-11/Codex/dictation-history",
                vault / "raw/codex/app-2026-09-11/dictation-history",
            )
            for root in roots:
                root.mkdir(parents=True)
                (root / "transcript.json").write_text('{"text":"Recorded voice instruction"}')
                (root / "voice.wav").write_bytes(b"RIFF\x00must-not-inline-audio")
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        audio = [record for record, origin in records if origin.endswith("voice.wav")]
        self.assertEqual(len(audio), 3)
        self.assertTrue(all("not interpreted or OCRed" in record["events"][0]["content"] for record in audio))
        self.assertTrue(all("must-not-inline-audio" not in record["events"][0]["content"] for record in audio))
        transcripts = [record for record, origin in records if origin.endswith("transcript.json")]
        self.assertEqual(len(transcripts), 3)
        self.assertTrue(all("Recorded voice instruction" in record["events"][0]["content"] for record in transcripts))

    def test_omp_blobs_are_catalogued_without_interpreting_content(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            blob = home / ".omp/agent/blobs/example.txt"
            blob.parent.mkdir(parents=True)
            blob.write_text("must-not-inline-blob-content")
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        [record] = [record for record, origin in records if origin == str(blob)]
        content = record["events"][0]["content"]
        self.assertNotIn("must-not-inline-blob-content", content)
        metadata = json.loads(content)
        self.assertEqual(metadata["size_bytes"], len("must-not-inline-blob-content"))
        self.assertIn("not interpreted or OCRed", metadata["content_status"])

    def test_omp_extension_source_and_bin_scripts_exclude_config_and_dependencies(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            root = repo / "tools/omp-extensions"
            for name, content in (
                ("extensions/example.ts", "export const savedExtension = true;"),
                ("bin/papercut", "#!/bin/sh\necho saved-extension-command"),
                ("config/registration.yml", "must-exclude-registration"),
                ("node_modules/example/index.js", "must-exclude-dependency"),
            ):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        content = "\n".join(event["content"] for record, _ in records for event in record["events"])
        self.assertIn("export const savedExtension = true;", content)
        self.assertIn("echo saved-extension-command", content)
        self.assertNotIn("must-exclude-registration", content)
        self.assertNotIn("must-exclude-dependency", content)

    def test_complete_skill_text_and_duplicate_origins_remain_available(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            text = "# Example Skill\n" + "Important implementation detail.\n" * 200 + "unique-final-detail"
            for path in (home / ".codex/skills/example/SKILL.md", repo / "skills/example/SKILL.md"):
                path.parent.mkdir(parents=True)
                path.write_text(text)
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        matches = [(record, origin) for record, origin in records if record["title"].endswith("example/SKILL.md")]
        self.assertEqual(len(matches), 2)
        self.assertEqual({record["conversation_id"] for record, _ in matches}, {matches[0][0]["conversation_id"]})
        self.assertEqual(matches[0][0]["events"][0]["content"], text)
        self.assertNotEqual(matches[0][1], matches[1][1])
        self.assertEqual(matches[0][0]["events"][0]["role"], "document")
        self.assertEqual(matches[0][0]["events"][1]["content"], "Artifact path: example/SKILL.md")

    def test_archived_text_assets_and_streamed_tar_have_explicit_binary_limits(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            assets = lacie / "AI-Agent-Data-Archive-2026-09-11/Codex/generated_images"
            assets.mkdir(parents=True)
            (assets / "diagram.png").write_bytes(b"\x89PNG\x00image-data")
            live = home / ".codex/visualizations/recent.html"
            live.parent.mkdir(parents=True)
            live.write_text("<main>Recent visual artifact</main>")
            pi_skill = home / ".pi/agent/skills/example/SKILL.md"
            pi_skill.parent.mkdir(parents=True)
            pi_skill.write_text("# A saved Pi skill")
            wip = lacie / "HearthOmpWIP/run/untracked.tar.gz"
            wip.parent.mkdir(parents=True)
            with tarfile.open(wip, "w:gz") as archive:
                for name, data in (("src/feature.rs", b"fn feature() {} // full ending"), ("private/.env", b"PRIVATE_TOKEN=credential-value"), ("images/example.png", b"\x89PNG"), ("../escape.md", b"must not read")):
                    member = tarfile.TarInfo(name)
                    member.size = len(data)
                    archive.addfile(member, io.BytesIO(data))
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
            self.assertFalse((base / "escape.md").exists())
        content = "\n".join(record["events"][0]["content"] for record, _ in records)
        self.assertIn("fn feature() {} // full ending", content)
        self.assertIn("Recent visual artifact", content)
        self.assertIn("A saved Pi skill", content)
        self.assertIn("diagram.png", content)
        self.assertIn("binary contents were not interpreted or OCRed", content)
        self.assertNotIn("image-data", content)
        self.assertNotIn("credential-value", content)
        self.assertNotIn("must not read", content)
        self.assertTrue(any("::src/feature.rs" in origin for _, origin in records))

    def test_tasks_catalogue_filter_and_credential_redaction(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home, lacie, vault, repo = [base / name for name in ("home", "lacie", "vault", "repo")]
            plans = home / ".claude/plans"
            plans.mkdir(parents=True)
            (plans / "plan.md").write_text("Plan uses PREFIX_TOKEN=private-fixture-value\nPreserve this detail")
            (plans / "auth.json").write_text('{"token":"must-exclude-auth"}')
            tasks = vault / "raw/claude-code/app-2026-09-11/tasks/run/1.json"
            tasks.parent.mkdir(parents=True)
            tasks.write_text('{"subject":"Saved task details"}')
            raw = vault / "raw/codex/sessions/rollout.jsonl"
            raw.parent.mkdir(parents=True)
            raw.write_text("must-not-reindex-transcript")
            (vault / "CATALOG.json").write_text(json.dumps({"files": {
                tasks.relative_to(vault).as_posix(): {"size": tasks.stat().st_size},
                raw.relative_to(vault).as_posix(): {"size": raw.stat().st_size},
            }}))
            records = list(saved.iter_saved_work(home, lacie, vault, repo))
        content = "\n".join(record["events"][0]["content"] for record, _ in records)
        self.assertIn("Saved task details", content)
        self.assertIn("Preserve this detail", content)
        self.assertIn("PREFIX_TOKEN=[redacted]", content)
        self.assertNotIn("private-fixture-value", content)
        self.assertNotIn("must-exclude-auth", content)
        self.assertNotIn("must-not-reindex-transcript", content)


if __name__ == "__main__":
    unittest.main()
