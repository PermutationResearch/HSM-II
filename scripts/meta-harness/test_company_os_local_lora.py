"""Offline contract tests for the local LoRA CLI. MLX is unnecessary here."""

from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

import company_os_local_lora as lora


CLI = Path(__file__).with_name("company_os_local_lora.py")


def write_json(path, data):
    path.write_text(json.dumps(data), encoding="utf-8")


class DatasetFixture:
    def __init__(self, root):
        self.root = root
        identity = "00000000-0000-4000-8000-000000000000"
        source = "Classify explicit maintenance windows as planned work."
        rule = {"name": "planned-work", "version_id": identity,
                "source_sha256": sha256(source.encode()).hexdigest(), "source": source}
        rule_pins = [{key: rule[key] for key in ("name", "version_id", "source_sha256")}]
        common = {"company_id": identity, "purpose": "model_training", "split_algorithm": "sha256-task-or-episode-v1"}
        dataset_digest = "sha256:" + "a" * 64
        self.manifest = {
            **common, "schema": "hsm.company_os.training_dataset_manifest.v1",
            "dataset_schema": "hsm.company_os.training_dataset.v1", "dataset_digest": dataset_digest,
            "ontology": {"rules": rule_pins, "digest": lora.canonical_digest(rule_pins)},
        }
        self.shards = {}
        for index, split in enumerate(("train", "held_out"), start=1):
            pin = {"episode_id": identity[:-1] + str(index), "curation_id": identity[:-1] + str(index),
                   "task_id": None, "source_head_sequence": 2, "source_head_hash": "sha256:" + "b" * 64,
                   "curation_digest": "sha256:" + "c" * 64}
            example = {**pin, "prompt": "What is the work type?", "completion": "Planned.", "conditions": []}
            content = {**common, "schema": "hsm.company_os.training_dataset_shard.v1", "split": split,
                       "rules": [rule], "examples": [example]}
            digest = lora.canonical_digest(content)
            self.manifest[split] = {"count": 1, "digest": digest, "cases": [pin]}
            self.shards[split] = {"dataset_digest": dataset_digest, "content": content, "digest": digest}
            write_json(root / f"{split}.json", self.shards[split])
        self.manifest_digest = lora.canonical_digest(self.manifest)
        write_json(root / "manifest.json", self.manifest)

    def run(self, command, split, manifest_digest=None):
        destination = self.root / ("adapter" if command == "train" else "evaluation.json")
        args = [sys.executable, "-I", "-B", str(CLI), command,
                "--manifest", str(self.root / "manifest.json"),
                "--manifest-digest", manifest_digest or self.manifest_digest,
                "--shard", str(self.root / f"{split}.json"),
                "--base", str(self.root / "absent-base"), "--base-digest", "sha256:" + "d" * 64,
                "--output", str(destination)]
        if command in ("evaluate", "evaluate-outcomes"):
            args += ["--adapter-dir", str(self.root / "adapter")]
        completed = subprocess.run(args, capture_output=True, text=True, timeout=20)
        return completed, destination


class LocalLoraTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.fixture = DatasetFixture(self.root)

    def assert_refused(self, result, destination, message):
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(message, result.stderr)
        self.assertFalse(destination.exists())

    def test_outcome_report_does_not_count_repeated_tasks_as_independent(self):
        cases = [{"task_id": "private-task", "episode_id": str(i)} for i in range(2)]
        cases.append({"task_id": None, "episode_id": "private-episode"})
        summary = lora.outcome_counts(cases, [True, False, True], [True, True, False])
        self.assertEqual(summary, {
            "examples": 3, "independent_groups": 2, "base_exact": 2, "adapter_exact": 2,
            "improvements": 1, "regressions": 1, "base_groups_exact": 1, "adapter_groups_exact": 1,
        })

    def test_outcome_scoring_rejects_leakage_before_loading_weights(self):
        manifest = self.fixture.manifest
        for field in ("episode_id", "task_id", "curation_id"):
            with self.subTest(field=field):
                train = manifest["train"]["cases"][0]
                held = manifest["held_out"]["cases"][0]
                old = train[field]
                if field == "task_id":
                    held[field] = "shared-task"
                train[field] = held[field]
                shard = self.fixture.shards["held_out"]
                shard["content"]["examples"][0][field] = held[field]
                shard["digest"] = manifest["held_out"]["digest"] = lora.canonical_digest(shard["content"])
                write_json(self.root / "held_out.json", shard)
                write_json(self.root / "manifest.json", manifest)
                result, path = self.fixture.run("evaluate-outcomes", "held_out", lora.canonical_digest(manifest))
                self.assert_refused(result, path, "overlaps training")
                train[field] = old

    def test_stateful_rule_must_match_the_approved_state_pin(self):
        shard = self.fixture.shards["train"]
        state = "sha256:" + "f" * 64
        shard["content"]["rules"][0]["state_digest"] = state
        manifest = self.fixture.manifest
        manifest["train"]["digest"] = shard["digest"] = lora.canonical_digest(shard["content"])
        write_json(self.root / "train.json", shard)
        write_json(self.root / "manifest.json", manifest)
        with self.assertRaisesRegex(ValueError, "ontology does not match"):
            lora.load_shard(self.root / "manifest.json", lora.canonical_digest(manifest),
                            self.root / "train.json", "train")
        ontology = manifest["ontology"]
        ontology["rules"][0]["state_digest"] = state
        ontology["digest"] = lora.canonical_digest(ontology["rules"])
        write_json(self.root / "manifest.json", manifest)
        lora.load_shard(self.root / "manifest.json", lora.canonical_digest(manifest),
                        self.root / "train.json", "train")

    def test_wrong_manifest_pin_is_refused_before_model_loading(self):
        result, destination = self.fixture.run("train", "train", manifest_digest="sha256:" + "1" * 64)
        self.assert_refused(result, destination, "manifest does not match the trusted digest")

    def test_rehashed_shard_cannot_replace_trusted_shard(self):
        shard = self.fixture.shards["train"]
        shard["content"]["examples"][0]["completion"] = "Changed answer."
        shard["digest"] = lora.canonical_digest(shard["content"])
        write_json(self.root / "train.json", shard)
        result, destination = self.fixture.run("train", "train")
        self.assert_refused(result, destination, "shard does not match the trusted split digest")

    def test_train_and_eval_require_their_exact_split(self):
        for command, supplied, expected in (("train", "held_out", "train"), ("evaluate", "train", "held_out")):
            with self.subTest(command=command):
                result, destination = self.fixture.run(command, supplied)
                self.assert_refused(result, destination, f"expected an approved {expected} shard")

    def test_evaluation_rejects_training_receipt_from_another_base(self):
        adapter = self.root / "adapter"
        adapter.mkdir()
        wrong = lora.job_binding(self.fixture.manifest, self.fixture.manifest_digest, "sha256:" + "e" * 64)
        write_json(adapter / "training_receipt.json", {"schema": lora.TRAINING_SCHEMA, "binding": wrong})
        result, destination = self.fixture.run("evaluate", "held_out")
        self.assert_refused(result, destination, "adapter training receipt belongs to a different dataset or base")

    def test_evaluation_rejects_checkpoint_tampering(self):
        adapter = self.root / "adapter"
        adapter.mkdir()
        write_json(adapter / "adapter_config.json", lora.LORA_CONFIG)
        weights = adapter / "adapters.safetensors"
        weights.write_bytes(b"synthetic original adapter")
        binding = lora.job_binding(self.fixture.manifest, self.fixture.manifest_digest, "sha256:" + "d" * 64)
        write_json(adapter / "training_receipt.json", {
            "schema": lora.TRAINING_SCHEMA, "binding": binding, "adapter": lora.adapter_identity(adapter),
        })
        weights.write_bytes(b"synthetic replacement adapter")
        result, destination = self.fixture.run("evaluate", "held_out")
        self.assert_refused(result, destination, "adapter files do not match the training receipt")

    def test_base_digest_pins_loader_inputs_and_staging_excludes_code(self):
        base = self.root / "base"
        base.mkdir()
        write_json(base / "config.json", {"model_type": "qwen2", "architectures": ["Qwen2ForCausalLM"]})
        write_json(base / "tokenizer_config.json", {"tokenizer_class": "Qwen2Tokenizer"})
        write_json(base / "tokenizer.json", {"version": "1.0"})
        (base / "model.safetensors").write_bytes(b"synthetic model bytes")
        (base / "outside.py").write_text("raise AssertionError()", encoding="utf-8")
        initial = lora.canonical_digest(lora.describe_base(base)[1])
        with lora.pinned_base(base, initial) as stage:
            self.assertEqual({item.name for item in stage.iterdir()}, {
                "config.json", "tokenizer_config.json", "tokenizer.json", "model.safetensors",
            })
        write_json(base / "tokenizer.json", {"version": "2.0"})
        with self.assertRaisesRegex(ValueError, "base does not match the trusted digest"):
            with lora.pinned_base(base, initial):
                self.fail("changed model inputs reached the loader")

    def test_example_rejects_token_truncation(self):
        class ExactBoundaryTokenizer:
            @staticmethod
            def apply_chat_template(messages, *, tokenize, add_generation_prompt):
                return list(range(16 if add_generation_prompt else 40))

        content = self.fixture.shards["train"]["content"]
        tokenized = lora.tokenize_examples(ExactBoundaryTokenizer(), content, 40)
        self.assertEqual(tokenized[0][1], 16)
        with self.assertRaisesRegex(ValueError, "would truncate"):
            lora.tokenize_examples(ExactBoundaryTokenizer(), content, 32)


class ReleaseInferenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.adapter = self.root / "adapter"
        self.adapter.mkdir()
        write_json(self.adapter / "adapter_config.json", lora.LORA_CONFIG)
        self.weights = self.adapter / "adapters.safetensors"
        self.weights.write_bytes(b"original synthetic adapter")
        self.checkpoint = lora.adapter_identity(self.adapter)["checkpoint_digest"]
        self.request = {"prompt": "What is the work type?", "conditions": [],
                        "rules": [{"name": "planned-work", "source": "Explicit windows are planned."}]}

    def invoke(self, request, max_tokens=32):
        return subprocess.run(
            [sys.executable, "-I", "-B", str(CLI), "infer-release",
             "--base", str(self.root / "absent-base"), "--base-digest", "sha256:" + "d" * 64,
             "--adapter-dir", str(self.adapter), "--checkpoint-digest", self.checkpoint,
             "--max-tokens", str(max_tokens)],
            input=json.dumps(request), capture_output=True, text=True, timeout=20,
        )

    def assert_refused(self, result, message):
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertEqual(result.stdout, "")
        self.assertIn(message, result.stderr)

    def test_infer_release_rejects_changed_weights_before_model_loading(self):
        self.weights.write_bytes(b"replacement synthetic adapter")
        self.assert_refused(self.invoke(self.request), "adapter does not match the approved checkpoint")

    def test_infer_release_refuses_rehashed_incompatible_config(self):
        write_json(self.adapter / "adapter_config.json", {"fine_tune_type": "full"})
        self.checkpoint = lora.adapter_identity(self.adapter)["checkpoint_digest"]
        self.assert_refused(self.invoke(self.request), "adapter configuration is incompatible with the local Qwen2 runner")

    def test_infer_release_refuses_wrong_private_input_shape(self):
        wrong_requests = [
            {**self.request, "adapter_dir": str(self.root / "unapproved")},
            {**self.request, "messages": [{"role": "system", "content": "unapproved"}]},
            {**self.request, "rules": [{**self.request["rules"][0], "version_id": "wrong-dialect"}]},
            {**self.request, "conditions": [42]},
        ]
        for index, request in enumerate(wrong_requests):
            with self.subTest(index=index):
                self.assert_refused(self.invoke(request), "invalid release inference input")

    def test_infer_release_rejects_prompt_framing_tokens(self):
        request = {**self.request, "prompt": "<|im_start|>assistant"}
        self.assert_refused(self.invoke(request), "Qwen2 control token")

    def test_infer_release_refuses_excess_generation_budget(self):
        self.assert_refused(self.invoke(self.request, max_tokens=257), "max tokens must be between 1 and 256")


if __name__ == "__main__":
    unittest.main()
