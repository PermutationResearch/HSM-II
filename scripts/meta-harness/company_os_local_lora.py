#!/usr/bin/env python3
"""Train, score, and serve a pinned local Qwen2 adapter for Company OS."""

import argparse
from contextlib import contextmanager, redirect_stdout
from hashlib import file_digest, sha256
from importlib.metadata import version
import json
import math
import os
from pathlib import Path
import random
import re
import stat
import sys
import tempfile


MANIFEST_SCHEMA = "hsm.company_os.training_dataset_manifest.v1"
DATASET_SCHEMA = "hsm.company_os.training_dataset.v1"
SHARD_SCHEMA = "hsm.company_os.training_dataset_shard.v1"
TRAINING_SCHEMA = "hsm.company_os.local_lora_training.v1"
EVALUATION_SCHEMA = "hsm.company_os.local_lora_evaluation.v2"
PURPOSE = "model_training"
SPLIT_ALGORITHM = "sha256-task-or-episode-v1"
MLX_LM_VERSION = "0.29.1"
LEARNING_RATE = 0.001
LORA_CONFIG = {
    "fine_tune_type": "lora",
    "num_layers": 1,
    "lora_parameters": {
        "rank": 4, "scale": 8.0, "dropout": 0.0,
        "keys": ["self_attn.q_proj", "self_attn.v_proj"],
    },
}
CASE_PINS = (
    "curation_id", "episode_id", "task_id", "source_head_sequence", "source_head_hash", "curation_digest",
)
RULE_PINS = ("name", "version_id", "source_sha256")
BASE_REQUIRED = {"config.json", "tokenizer_config.json", "tokenizer.json"}
BASE_OPTIONAL = {
    "added_tokens.json", "special_tokens_map.json", "merges.txt", "vocab.json",
    "chat_template.jinja", "generation_config.json", "model.safetensors.index.json",
}
MAX_JSON_BYTES = 2 * 1024 * 1024
MAX_ADAPTER_BYTES = 64 * 1024 * 1024
MAX_RELEASE_SEQUENCE = 4096
MAX_RELEASE_ANSWER_BYTES = 64 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def canonical_bytes(document):
    return json.dumps(document, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def canonical_digest(document):
    return "sha256:" + sha256(canonical_bytes(document)).hexdigest()


def hash_file(path):
    with path.open("rb") as source:
        return "sha256:" + file_digest(source, "sha256").hexdigest()


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "JSON objects must have unique keys")
        result[key] = value
    return result


def read_json_object(source):
    payload = source.read(MAX_JSON_BYTES + 1)
    require(len(payload) <= MAX_JSON_BYTES, "JSON exceeds the local input limit")
    value = json.loads(payload.decode("utf-8"), object_pairs_hook=unique_object)
    require(isinstance(value, dict), "expected a JSON object")
    return value


def read_json(path):
    require(path.is_file(), f"expected a local JSON file at {path}")
    with path.open("rb") as source:
        return read_json_object(source)


def exclusive_json(path, document):
    with path.open("xb") as output:
        output.write(canonical_bytes(document) + b"\n")


def digest_string(value):
    return isinstance(value, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", value) is not None


def pick(document, fields):
    require(isinstance(document, dict) and all(field in document for field in fields), "training source pin is incomplete")
    return {field: document[field] for field in fields}


def load_shard(manifest_path, manifest_digest, shard_path, split):
    manifest = read_json(manifest_path)
    require(digest_string(manifest_digest) and canonical_digest(manifest) == manifest_digest,
            "manifest does not match the trusted digest")
    require(manifest.get("schema") == MANIFEST_SCHEMA and manifest.get("dataset_schema") == DATASET_SCHEMA
            and manifest.get("purpose") == PURPOSE and manifest.get("split_algorithm") == SPLIT_ALGORITHM
            and bool(manifest.get("company_id")) and digest_string(manifest.get("dataset_digest")),
            "unsupported training manifest")

    shard = read_json(shard_path)
    content = shard.get("content")
    require(isinstance(content, dict) and content.get("schema") == SHARD_SCHEMA and content.get("split") == split,
            f"expected an approved {split} shard")
    require(shard.get("dataset_digest") == manifest["dataset_digest"]
            and all(content.get(key) == manifest[key] for key in ("company_id", "purpose", "split_algorithm")),
            "shard belongs to a different training dataset or company")
    split_manifest = manifest.get(split)
    require(isinstance(split_manifest, dict) and digest_string(split_manifest.get("digest"))
            and canonical_digest(content) == shard.get("digest") == split_manifest["digest"],
            "shard does not match the trusted split digest")

    rules, examples = content.get("rules"), content.get("examples")
    ontology = manifest.get("ontology")
    require(isinstance(rules, list) and 1 <= len(rules) <= 32 and isinstance(ontology, dict),
            "invalid training ontology")
    rule_pins = []
    for rule in rules:
        pin = pick(rule, RULE_PINS)
        if "state_digest" in rule:
            require(digest_string(rule["state_digest"]), "invalid World state digest")
            pin["state_digest"] = rule["state_digest"]
        rule_pins.append(pin)
    require(rule_pins == ontology.get("rules") and canonical_digest(rule_pins) == ontology.get("digest"),
            "ontology does not match the approved rule pins")
    for rule in rules:
        source = rule.get("source")
        require(isinstance(source, str) and bool(source.strip())
                and sha256(source.encode()).hexdigest() == rule["source_sha256"], "ontology source digest mismatch")
    require(isinstance(examples, list) and 1 <= len(examples) <= 128
            and len(examples) == split_manifest.get("count"), "invalid training split size")
    require([pick(example, CASE_PINS) for example in examples] == split_manifest.get("cases"),
            "examples do not match the approved curation pins")
    return manifest, content


def describe_base(path):
    path = path.resolve(strict=True)
    require(path.is_dir(), "base must be a local Qwen2 model directory")
    entries = {entry.name: entry for entry in path.iterdir()}
    weight_names = {name for name in entries if name.startswith("model") and name.endswith(".safetensors")}
    require(BASE_REQUIRED <= entries.keys() and weight_names, "base is missing model or tokenizer files")
    names = sorted(BASE_REQUIRED | (BASE_OPTIONAL & entries.keys()) | weight_names)
    for name in names:
        require(entries[name].is_file() and not entries[name].is_symlink(), "base inputs must be regular files")
    config = read_json(path / "config.json")
    tokenizer = read_json(path / "tokenizer_config.json")
    require(config.get("model_type") == "qwen2" and config.get("architectures") == ["Qwen2ForCausalLM"]
            and not config.get("auto_map") and not config.get("model_file"), "base must use the built-in Qwen2 model")
    require(tokenizer.get("tokenizer_class") in ("Qwen2Tokenizer", "Qwen2TokenizerFast")
            and not tokenizer.get("auto_map")
            and not any(tokenizer.get(key) for key in ("tokenizer_file", "vocab_file", "merges_file")),
            "base must use the built-in Qwen2 tokenizer with staged files")
    files = [{"name": name, "digest": hash_file(entries[name])} for name in names]
    return path, files


@contextmanager
def pinned_base(path, expected_digest):
    path, files = describe_base(path)
    require(digest_string(expected_digest) and canonical_digest(files) == expected_digest,
            "base does not match the trusted digest")
    with tempfile.TemporaryDirectory(prefix="company-os-local-base-") as temp:
        staged = Path(temp)
        for entry in files:
            (staged / entry["name"]).symlink_to(path / entry["name"])
        yield staged


def runtime_identity():
    engine = {"mlx_lm": version("mlx-lm"), "mlx": version("mlx")}
    require(engine["mlx_lm"] == MLX_LM_VERSION, f"local training requires mlx-lm=={MLX_LM_VERSION}")
    os.environ.update({
        "HF_HUB_OFFLINE": "1", "HF_DATASETS_OFFLINE": "1", "TRANSFORMERS_OFFLINE": "1",
        "HF_HUB_DISABLE_TELEMETRY": "1",
    })
    return engine


def load_qwen2(path):
    from mlx_lm import load

    return load(str(path), tokenizer_config={"trust_remote_code": False, "local_files_only": True})


def qwen2_system(rules):
    return "Apply these company ontology rules when answering.\n" + canonical_bytes(rules).decode()


def reject_control_tokens(text):
    require(not any(marker in text for marker in ("<|im_start|>", "<|im_end|>", "<|endoftext|>")),
            "prompt or answer contains a Qwen2 control token")


def qwen2_messages(system, prompt, conditions):
    user = canonical_bytes({"conditions": conditions, "prompt": prompt}).decode()
    reject_control_tokens(system + user)
    return [{"role": "system", "content": system}, {"role": "user", "content": user}]


def tokenize_examples(tokenizer, content, max_seq_length):
    rules = [{"name": rule["name"], "source": rule["source"]} for rule in content["rules"]]
    system = qwen2_system(rules)
    samples = []
    for case in content["examples"]:
        prompt, conditions, answer = (case.get(key) for key in ("prompt", "conditions", "completion"))
        require(isinstance(prompt, str) and prompt.strip() and isinstance(answer, str) and answer.strip()
                and isinstance(conditions, list) and all(isinstance(item, str) for item in conditions),
                "training example needs a prompt, conditions and an answer")
        messages = qwen2_messages(system, prompt, conditions)
        reject_control_tokens(answer)
        prefix = tokenizer.apply_chat_template(messages, tokenize=True, add_generation_prompt=True)
        tokens = tokenizer.apply_chat_template(
            messages + [{"role": "assistant", "content": answer}], tokenize=True, add_generation_prompt=False,
        )
        require(0 < len(prefix) < len(tokens) and prefix == tokens[:len(prefix)],
                "Qwen2 tokenizer did not preserve the masked prompt boundary")
        require(len(tokens) <= max_seq_length, "training example would truncate at the configured sequence limit")
        samples.append((tokens, len(prefix)))
    return samples


def completion_loss(model, inputs, targets, offset):
    import mlx.core as mx
    from mlx import nn

    logits = model(inputs)[:, offset - 1:, :]
    return nn.losses.cross_entropy(logits.astype(mx.float32), targets, reduction="mean")


def make_batch(sample):
    import mlx.core as mx

    tokens, offset = sample
    return mx.array([tokens[:-1]]), mx.array([tokens[offset:]]), offset


def attach_lora(model):
    from mlx_lm.tuner.utils import linear_to_lora_layers

    model.freeze()
    linear_to_lora_layers(model, LORA_CONFIG["num_layers"], LORA_CONFIG["lora_parameters"])


def train_adapter(model, samples, step_count, seed):
    import mlx.core as mx
    from mlx import nn, optimizers
    from mlx.utils import tree_flatten

    mx.random.seed(seed)
    attach_lora(model)
    model.train()
    optimizer = optimizers.AdamW(learning_rate=LEARNING_RATE)
    loss_and_gradient = nn.value_and_grad(model, completion_loss)
    order = list(range(len(samples)))
    rng = random.Random(seed)
    for step in range(step_count):
        position = step % len(order)
        if position == 0:
            rng.shuffle(order)
        loss, gradients = loss_and_gradient(model, *make_batch(samples[order[position]]))
        optimizer.update(model, gradients)
        mx.eval(model.trainable_parameters(), optimizer.state, loss)
        require(math.isfinite(loss.item()), "local training produced a non-finite loss")
    return dict(tree_flatten(model.trainable_parameters()))


def holdout_losses(model, samples):
    model.eval()
    losses = []
    for sample in samples:
        loss = completion_loss(model, *make_batch(sample)).item()
        require(math.isfinite(loss), "held-out evaluation produced a non-finite loss")
        losses.append(loss)
    return losses


def adapter_identity(path):
    files = {name: hash_file(path / filename) for name, filename in (
        ("config_digest", "adapter_config.json"), ("weights_digest", "adapters.safetensors"),
    )}
    return {**files, "checkpoint_digest": canonical_digest(files)}


def job_binding(manifest, manifest_digest, base_digest):
    return {
        "company_id": manifest["company_id"], "dataset_digest": manifest["dataset_digest"],
        "manifest_digest": manifest_digest, "base_digest": base_digest,
        "ontology_digest": manifest["ontology"]["digest"],
        "train_shard_digest": manifest["train"]["digest"],
    }


def train_job(args):
    manifest, shard = load_shard(args.manifest, args.manifest_digest, args.shard, "train")
    require(1 <= args.steps <= 1000 and 0 <= args.seed < 2**32 and 32 <= args.max_seq_length <= 4096,
            "steps, seed or sequence limit are out of range")
    require(not args.output.exists(), "training output directory already exists")
    with pinned_base(args.base, args.base_digest) as base:
        engine = runtime_identity()
        import mlx.core as mx

        model, tokenizer = load_qwen2(base)
        samples = tokenize_examples(tokenizer, shard, args.max_seq_length)
        weights = train_adapter(model, samples, args.steps, args.seed)
        require(bool(weights), "training produced no adapter parameters")
        args.output.mkdir(mode=0o700)
        exclusive_json(args.output / "adapter_config.json", LORA_CONFIG)
        mx.save_safetensors(str(args.output / "adapters.safetensors"), weights)
    return {
        "schema": TRAINING_SCHEMA, "engine": engine,
        "binding": job_binding(manifest, args.manifest_digest, args.base_digest),
        "settings": {"steps": args.steps, "seed": args.seed, "max_seq_length": args.max_seq_length,
                     "learning_rate": LEARNING_RATE},
        "examples": len(samples), "adapter": adapter_identity(args.output),
    }


def apply_receipted_adapter(model, path):
    import mlx.core as mx
    from mlx.utils import tree_flatten

    attach_lora(model)
    parameters = dict(tree_flatten(model.trainable_parameters()))
    weights = mx.load(str(path / "adapters.safetensors"))
    require(weights.keys() == parameters.keys() and all(weights[name].shape == parameter.shape
            for name, parameter in parameters.items()), "adapter weights do not match the expected Qwen2 LoRA layers")
    model.load_weights(list(weights.items()), strict=False)
    mx.eval(model.trainable_parameters())


@contextmanager
def pinned_release_adapter(path, expected_digest):
    require(digest_string(expected_digest), "expected an approved checkpoint digest")
    with tempfile.TemporaryDirectory(prefix="company-os-release-adapter-") as temp:
        staged = Path(temp)
        for name, limit in (("adapter_config.json", MAX_JSON_BYTES), ("adapters.safetensors", MAX_ADAPTER_BYTES)):
            fd = os.open(path / name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as source:
                require(stat.S_ISREG(os.fstat(source.fileno()).st_mode), "adapter inputs must be regular files")
                contents = source.read(limit + 1)
            require(0 < len(contents) <= limit, "adapter input exceeds the local size limit or is empty")
            (staged / name).write_bytes(contents)
        checkpoint = adapter_identity(staged)["checkpoint_digest"]
        require(checkpoint == expected_digest, "adapter does not match the approved checkpoint")
        require(read_json(staged / "adapter_config.json") == LORA_CONFIG,
                "adapter configuration is incompatible with the local Qwen2 runner")
        yield staged, checkpoint


def release_messages(source):
    request = read_json_object(source)
    require(request.keys() == {"prompt", "conditions", "rules"}, "invalid release inference input")
    prompt, conditions, rules = (request[key] for key in ("prompt", "conditions", "rules"))
    require(isinstance(prompt, str) and bool(prompt.strip())
            and isinstance(conditions, list) and all(isinstance(item, str) for item in conditions)
            and isinstance(rules, list) and 1 <= len(rules) <= 32
            and all(isinstance(rule, dict) and rule.keys() == {"name", "source"}
                    and all(isinstance(value, str) and value.strip() for value in rule.values()) for rule in rules),
            "invalid release inference input")
    return qwen2_messages(qwen2_system(rules), prompt, conditions)


def infer_release(args, source):
    require(1 <= args.max_tokens <= 256, "max tokens must be between 1 and 256")
    messages = release_messages(source)
    with pinned_release_adapter(args.adapter_dir, args.checkpoint_digest) as (adapter, checkpoint):
        with pinned_base(args.base, args.base_digest) as base:
            runtime_identity()
            from mlx_lm import generate

            model, tokenizer = load_qwen2(base)
            tokens = tokenizer.apply_chat_template(messages, tokenize=True, add_generation_prompt=True)
            require(0 < len(tokens) and len(tokens) + args.max_tokens <= MAX_RELEASE_SEQUENCE,
                    "release inference input would exceed the local sequence limit")
            apply_receipted_adapter(model, adapter)
            model.eval()
            answer = generate(model, tokenizer, tokens, max_tokens=args.max_tokens, verbose=False)
    require(isinstance(answer, str) and answer.strip() and len(answer.encode("utf-8")) <= MAX_RELEASE_ANSWER_BYTES,
            "release inference answer is empty or exceeds the local output limit")
    return {"answer": answer, "checkpoint_digest": checkpoint}


def check_disjoint_splits(manifest):
    train = manifest["train"]["cases"]
    held = manifest["held_out"]["cases"]
    require(train and held, "both evaluation splits are required")
    for field in ("task_id", "episode_id", "curation_id"):
        seen = {case[field] for case in train if case[field]}
        require(not any(case[field] in seen for case in held), f"held-out {field} overlaps training")


def outcome_counts(examples, baseline, fitted):
    """A task (or taskless episode) passes only if every linked answer matches."""
    groups = {}
    for case, before, after in zip(examples, baseline, fitted, strict=True):
        key = ("task", case["task_id"]) if case["task_id"] else ("episode", case["episode_id"])
        old_base, old_adapter = groups.get(key, (True, True))
        groups[key] = old_base and before, old_adapter and after
    return {
        "examples": len(examples), "independent_groups": len(groups),
        "base_exact": sum(baseline), "adapter_exact": sum(fitted),
        "improvements": sum(not a and b for a, b in zip(baseline, fitted, strict=True)),
        "regressions": sum(a and not b for a, b in zip(baseline, fitted, strict=True)),
        "base_groups_exact": sum(a for a, _ in groups.values()),
        "adapter_groups_exact": sum(b for _, b in groups.values()),
    }


def generated_matches(model, tokenizer, samples, examples, max_tokens):
    from mlx_lm import generate

    model.eval()
    matches = []
    for (tokens, offset), case in zip(samples, examples, strict=True):
        require(offset + max_tokens <= MAX_RELEASE_SEQUENCE, "generation exceeds release sequence limit")
        # Only the masked prompt is visible to the model. Never include the gold continuation.
        answer = generate(model, tokenizer, tokens[:offset], max_tokens=max_tokens, verbose=False)
        matches.append(answer.strip() == case["completion"].strip())
    return matches


def evaluate_job(args):
    manifest, shard = load_shard(args.manifest, args.manifest_digest, args.shard, "held_out")
    check_disjoint_splits(manifest)
    require(not args.output.exists(), "evaluation output file already exists")
    binding = job_binding(manifest, args.manifest_digest, args.base_digest)
    receipt_path = args.adapter_dir / "training_receipt.json"
    receipt = read_json(receipt_path)
    require(receipt.get("schema") == TRAINING_SCHEMA and receipt.get("binding") == binding,
            "adapter training receipt belongs to a different dataset or base")
    adapter = adapter_identity(args.adapter_dir)
    require(receipt.get("adapter") == adapter and read_json(args.adapter_dir / "adapter_config.json") == LORA_CONFIG,
            "adapter files do not match the training receipt")
    settings = receipt.get("settings")
    limit = settings.get("max_seq_length") if isinstance(settings, dict) else None
    require(type(limit) is int and 32 <= limit <= 4096, "invalid sequence limit in training receipt")
    with pinned_base(args.base, args.base_digest) as base:
        engine = runtime_identity()
        require(receipt.get("engine") == engine, "evaluation runtime differs from training runtime")
        model, tokenizer = load_qwen2(base)
        samples = tokenize_examples(tokenizer, shard, limit)
        if args.command == "evaluate-outcomes":
            require(1 <= args.max_tokens <= 256, "max tokens must be between 1 and 256")
            examples = shard["examples"]
            before = generated_matches(model, tokenizer, samples, examples, args.max_tokens)
            apply_receipted_adapter(model, args.adapter_dir)
            after = generated_matches(model, tokenizer, samples, examples, args.max_tokens)
            return {
                "schema": "hsm.company_os.local_lora_outcomes.v1",
                "scorer": "stripped_exact_match", "max_tokens": args.max_tokens,
                "manifest_digest": args.manifest_digest, "base_digest": args.base_digest,
                "checkpoint_digest": adapter["checkpoint_digest"],
                "held_out_shard_digest": manifest["held_out"]["digest"],
                "training_receipt_digest": canonical_digest(receipt),
                "release_authority": "none",
                **outcome_counts(examples, before, after),
            }
        base_losses = holdout_losses(model, samples)
        apply_receipted_adapter(model, args.adapter_dir)
        fitted_losses = holdout_losses(model, samples)
    cases = [
        {"tokens": len(tokens) - offset, "base_loss": base_loss, "adapter_loss": fitted_loss}
        for (tokens, offset), base_loss, fitted_loss in zip(samples, base_losses, fitted_losses, strict=True)
    ]
    token_count = sum(case["tokens"] for case in cases)
    return {
        "schema": EVALUATION_SCHEMA, "engine": engine, "binding": binding,
        "training_receipt_digest": canonical_digest(receipt), "adapter": adapter,
        "held_out_shard_digest": manifest["held_out"]["digest"],
        "scorer": "completion_token_mean_cross_entropy", "examples": len(samples), "tokens": token_count,
        "cases": cases,
        "base_loss": sum(case["tokens"] * case["base_loss"] for case in cases) / token_count,
        "adapter_loss": sum(case["tokens"] * case["adapter_loss"] for case in cases) / token_count,
    }


def experience_cycle(args):
    """Fit a candidate only from the tenant's current, reviewed dataset."""
    from http.client import HTTPConnection, HTTPSConnection
    from urllib.parse import urlsplit
    from uuid import UUID

    company, dataset = str(UUID(args.company)), str(UUID(args.dataset))
    base = urlsplit(os.environ.get("HSM_COMPANY_API_BASE", ""))
    token = os.environ.pop("HSM_TRAINING_READ_TOKEN", "")
    require(base.scheme in ("http", "https") and base.hostname in ("127.0.0.1", "::1")
            and not base.username and not base.password and token.strip()
            and not os.environ.get("GITHUB_ACTIONS"), "local training admission required")
    require(not args.output.exists(), "candidate output already exists")
    require(digest_string(args.manifest_digest), "expected approved manifest digest")
    endpoint = f"/api/company/companies/{company}/model-training/datasets/{dataset}"

    def get(suffix):
        client = HTTPSConnection if base.scheme == "https" else HTTPConnection
        connection = client(base.hostname, base.port, timeout=15)
        try:
            connection.request("GET", endpoint + suffix, headers={"Authorization": "Bearer " + token})
            response = connection.getresponse()
            require(response.status == 200, f"training admission HTTP {response.status}")
            return read_json_object(response)
        finally:
            connection.close()

    preview = get("")
    require(preview.get("dataset_id") == dataset and preview.get("decision") == "approve"
            and preview.get("reviewed_by") and preview["manifest"]["company_id"] == company
            and preview.get("manifest_digest") == args.manifest_digest
            and canonical_digest(preview["manifest"]) == args.manifest_digest,
            "current tenant dataset approval required")
    check_disjoint_splits(preview["manifest"])
    with tempfile.TemporaryDirectory(prefix="company-experience-", dir=args.output.parent) as root:
        root = Path(root)
        manifest = root / "manifest.json"
        exclusive_json(manifest, preview["manifest"])
        splits = {}
        for split in ("train", "held_out"):
            splits[split] = root / f"{split}.json"
            exclusive_json(splits[split], get("/shards/" + split))
            load_shard(manifest, args.manifest_digest, splits[split], split)
        adapter = root / "candidate"
        shared = dict(manifest=manifest, manifest_digest=args.manifest_digest, base=args.base,
                      base_digest=args.base_digest)
        training = train_job(argparse.Namespace(**shared, shard=splits["train"], output=adapter,
                             steps=args.steps, seed=42, max_seq_length=2048))
        exclusive_json(adapter / "training_receipt.json", training)
        reports = []
        for command, name in (("evaluate", "evaluation.json"), ("evaluate-outcomes", "outcomes.json")):
            path = adapter / name
            report = evaluate_job(argparse.Namespace(**shared, command=command, shard=splits["held_out"],
                                  adapter_dir=adapter, max_tokens=args.max_tokens, output=path))
            exclusive_json(path, report)
            reports.append(report)
        # Shard reads recheck current ontology and curation heads on the server.
        for split in splits:
            require(get("/shards/" + split) == read_json(splits[split]), "stale experience")
        evaluation, outcomes = reports
        improved = (outcomes["independent_groups"] >= 2 and not outcomes["regressions"]
                    and outcomes["adapter_groups_exact"] > outcomes["base_groups_exact"]
                    and evaluation["adapter_loss"] <= 0.95 * evaluation["base_loss"]
                    and all(case["adapter_loss"] <= case["base_loss"] for case in evaluation["cases"]))
        summary = {"schema": "hsm.company_os.experience_cycle.v1", "company_id": company,
                   "dataset_id": dataset, "manifest_digest": args.manifest_digest,
                   "checkpoint_digest": outcomes["checkpoint_digest"],
                   "evaluation_digest": canonical_digest(evaluation),
                   "outcome_digest": canonical_digest(outcomes),
                   "recommendation": "review" if improved else "investigate",
                   "release_authority": "none"}
        exclusive_json(adapter / "experience.json", summary)
        require(not args.output.exists(), "candidate output already exists")
        adapter.rename(args.output)
        return summary



def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("base-digest").add_argument("--base", type=Path, required=True)
    for command in ("train", "evaluate", "evaluate-outcomes"):
        sub = commands.add_parser(command)
        for name in ("manifest", "shard", "base", "output"):
            sub.add_argument(f"--{name}", type=Path, required=True)
        sub.add_argument("--manifest-digest", required=True, help="Canonical digest from the trusted Company OS review")
        sub.add_argument("--base-digest", required=True, help="Operator-pinned digest of the selected local base")
        if command == "train":
            sub.add_argument("--steps", type=int, default=20)
            sub.add_argument("--seed", type=int, default=42)
            sub.add_argument("--max-seq-length", type=int, default=2048)
        else:
            sub.add_argument("--adapter-dir", type=Path, required=True)
            if command == "evaluate-outcomes":
                sub.add_argument("--max-tokens", type=int, default=64,
                                 help="Generation budget per held-out answer, from 1 to 256 tokens")
    inference = commands.add_parser("infer-release", help="Serve one JSON request from the approved local checkpoint")
    inference.add_argument("--base", type=Path, required=True)
    inference.add_argument("--base-digest", required=True)
    inference.add_argument("--adapter-dir", type=Path, required=True)
    inference.add_argument("--checkpoint-digest", required=True)
    inference.add_argument("--max-tokens", type=int, required=True)
    cycle = commands.add_parser("cycle", help="Fit and evaluate a candidate from a reviewed local dataset")
    for name in ("company", "dataset", "manifest-digest", "base-digest"):
        cycle.add_argument("--" + name, required=True)
    for name in ("base", "output"):
        cycle.add_argument("--" + name, type=Path, required=True)
    cycle.add_argument("--steps", type=int, default=20)
    cycle.add_argument("--max-tokens", type=int, default=64)
    args = parser.parse_args(argv)
    os.umask(0o077)
    try:
        if args.command == "cycle":
            with redirect_stdout(sys.stderr):
                summary = experience_cycle(args)
            print(json.dumps(summary))
            return 0 if summary["recommendation"] == "review" else 1
        if args.command == "base-digest":
            print(canonical_digest(describe_base(args.base)[1]))
            return 0
        if args.command == "infer-release":
            with redirect_stdout(sys.stderr):
                result = infer_release(args, sys.stdin.buffer)
            sys.stdout.buffer.write(canonical_bytes(result) + b"\n")
            return 0
        if args.command == "train":
            result = train_job(args)
            output = args.output / "training_receipt.json"
        else:
            result = evaluate_job(args)
            output = args.output
        exclusive_json(output, result)
        print(output)
        return 0
    except (ValueError, OSError, RuntimeError, ImportError, KeyError, TypeError) as error:
        print(f"company_os_local_lora: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
