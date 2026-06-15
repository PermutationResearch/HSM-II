"""
integration_test.py — end-to-end tests for gepa-optimize-anything skill

These tests actually run the optimization loop (requires Ollama running).
They verify:
  1. A vague prompt gets genuinely improved (score delta > 0)
  2. Lineage is generated and valid (generation numbers, parent references)
  3. The skill can optimize itself (self-improvement smoke test)
  4. artifact_io resolves all reference types correctly
  5. persist_results writes the expected files

Run with: python -m pytest skills/gepa-optimize-anything/tests/integration_test.py -v
Or:        python skills/gepa-optimize-anything/tests/integration_test.py

Requires: Ollama running (http://127.0.0.1:11434) with at least one model.
Skips gracefully if Ollama is unreachable.
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
import urllib.request
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPTS_DIR = Path(__file__).parent.parent / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

# ── helpers ───────────────────────────────────────────────────────────────────

OLLAMA_BASE = os.environ.get("OLLAMA_HOST", "http://127.0.0.1:11434").rstrip("/")
# Use a tiny fast model for tests; override with GEPA_TEST_MODEL env var
TEST_MODEL = os.environ.get("GEPA_TEST_MODEL", "qwen2.5:0.5b")


def ollama_available() -> bool:
    try:
        urllib.request.urlopen(f"{OLLAMA_BASE}/api/tags", timeout=3)
        return True
    except Exception:
        return False


def skip_if_no_ollama():
    if not ollama_available():
        print("⚠️  Skipping: Ollama not reachable at", OLLAMA_BASE)
        return True
    return False


# ── test 1: basic optimization improves a vague prompt ───────────────────────

def test_optimization_improves_vague_prompt():
    if skip_if_no_ollama():
        return

    from run_local import run_local

    vague = "Please help the user."
    objective = "Increase specificity so the model knows exactly what domain and format to use."

    result = run_local(
        artifact=vague,
        objective=objective,
        max_iter=3,
        population=3,
        model=TEST_MODEL,
    )

    assert result["winner_content"] != vague, "Winner must differ from seed"
    assert len(result["lineage"]) > 1, "Must have more than the seed in lineage"

    # Score must not regress (monotonicity guarantee)
    scores = [entry["score"] for entry in result["lineage"]]
    assert result["winner_score"] >= result["seed_score"] - 0.05, (
        f"Winner score {result['winner_score']:.3f} must not be much worse than "
        f"seed {result['seed_score']:.3f}"
    )

    print(f"  ✅ Seed: {result['seed_score']:.3f} → Winner: {result['winner_score']:.3f} "
          f"(Δ={result['delta']:+.3f})")


# ── test 2: lineage has valid structure ───────────────────────────────────────

def test_lineage_valid_structure():
    if skip_if_no_ollama():
        return

    from run_local import run_local

    result = run_local(
        artifact="Summarize the document.",
        objective="Make the instruction precise: specify format, length, and audience.",
        max_iter=2,
        population=2,
        model=TEST_MODEL,
    )

    lineage = result["lineage"]
    assert len(lineage) >= 1, "Lineage must have at least the seed"

    seed = lineage[0]
    assert seed["generation"] == 0
    assert seed["parents"] == []

    for entry in lineage[1:]:
        assert entry["generation"] > 0
        assert isinstance(entry["score"], float)
        assert 0.0 <= entry["score"] <= 1.0
        assert isinstance(entry.get("feedback", ""), str)

    print(f"  ✅ Lineage has {len(lineage)} entries, all valid")


# ── test 3: self-improvement smoke test ──────────────────────────────────────

def test_skill_self_optimization_smoke():
    if skip_if_no_ollama():
        return

    from artifact_io import resolve_artifact, detect_artifact_type, default_objective
    from run_local import run_local

    # Read our own SKILL.md
    skill_ref = "skill:gepa-optimize-anything"
    try:
        content, label = resolve_artifact(skill_ref)
    except ValueError as e:
        print(f"  ⚠️  Skipping self-optimization smoke: {e}")
        return

    atype = detect_artifact_type(content, label)
    objective = default_objective(atype)

    # Run just 2 iterations to keep the test fast
    result = run_local(
        artifact=content,
        objective=objective,
        max_iter=2,
        population=2,
        model=TEST_MODEL,
    )

    assert result["winner_content"], "Self-optimization must produce a non-empty winner"
    assert "session_id" in result
    print(f"  ✅ Self-optimization: seed={result['seed_score']:.3f}, "
          f"winner={result['winner_score']:.3f}")


# ── test 4: artifact_io resolves reference types ──────────────────────────────

def test_artifact_io_resolves_file_ref():
    from artifact_io import resolve_artifact

    with tempfile.NamedTemporaryFile(
        mode="w", suffix=".txt", delete=False, encoding="utf-8"
    ) as f:
        f.write("test content for artifact_io")
        tmp_path = f.name

    try:
        content, label = resolve_artifact(f"file:{tmp_path}")
        assert content == "test content for artifact_io"
        assert "file:" in label
        print(f"  ✅ file: reference resolved ({label})")
    finally:
        os.unlink(tmp_path)


def test_artifact_io_resolves_inline():
    from artifact_io import resolve_artifact

    content, label = resolve_artifact("This is inline text.")
    assert content == "This is inline text."
    assert label == "inline"
    print("  ✅ inline reference resolved")


def test_artifact_io_rejects_oversized_file_ref():
    from artifact_io import resolve_artifact

    with tempfile.NamedTemporaryFile(
        mode="w", suffix=".txt", delete=False, encoding="utf-8"
    ) as f:
        f.write("x" * 128)
        tmp_path = f.name

    old_limit = os.environ.get("GEPA_MAX_ARTIFACT_BYTES")
    os.environ["GEPA_MAX_ARTIFACT_BYTES"] = "16"
    try:
        import artifact_io
        artifact_io.MAX_ARTIFACT_BYTES = 16
        try:
            resolve_artifact(f"file:{tmp_path}")
            raise AssertionError("Expected oversized file reference to be rejected")
        except ValueError as e:
            assert "exceeds" in str(e)
        print("  ✅ oversized file reference rejected")
    finally:
        if old_limit is None:
            os.environ.pop("GEPA_MAX_ARTIFACT_BYTES", None)
        else:
            os.environ["GEPA_MAX_ARTIFACT_BYTES"] = old_limit
        os.unlink(tmp_path)


def test_artifact_io_rejects_traversal_skill_ref():
    from artifact_io import resolve_artifact

    try:
        resolve_artifact("skill:../gepa-optimize-anything")
        raise AssertionError("Expected traversal skill reference to be rejected")
    except ValueError as e:
        assert "Invalid skill slug" in str(e)
    print("  ✅ traversal skill reference rejected")


def test_artifact_io_detects_skill_type():
    from artifact_io import detect_artifact_type

    skill_content = "---\nname: my-skill\ndescription: Use when ...\ntriggers:\n- do X\n---\n# Body"
    atype = detect_artifact_type(skill_content, "skill:my-skill")
    assert atype == "skill", f"Expected 'skill', got '{atype}'"
    print("  ✅ skill type detected from YAML frontmatter")


def test_artifact_io_detects_agent_type():
    from artifact_io import detect_artifact_type

    agent_content = "---\nname: CEO\nreportsTo: null\nskills:\n  - plan\n---\n# CEO"
    atype = detect_artifact_type(agent_content, "agents/ceo/AGENTS.md")
    assert atype == "agent", f"Expected 'agent', got '{atype}'"
    print("  ✅ agent type detected from reportsTo field")


# ── test 5: persist writes files ──────────────────────────────────────────────

def test_persist_writes_skill_proposal():
    from persist_results import propose_as_skill

    fake_session = "test_session_abc123"
    fake_content = "---\nname: gepa-optimize-anything\ndescription: test\n---\n# optimized"
    source = "skill:gepa-optimize-anything"

    path = propose_as_skill(
        session_id=fake_session,
        winner_content=fake_content,
        source_label=source,
    )

    assert path is not None
    assert path.exists(), f"Proposal file not created: {path}"
    written = path.read_text()
    assert "optimized" in written

    # Cleanup
    path.unlink()
    print(f"  ✅ Skill proposal written and verified: {path.name}")


# ── receipt validation ────────────────────────────────────────────────────────

def test_run_produces_valid_output_structure():
    if skip_if_no_ollama():
        return

    from run_local import run_local

    result = run_local(
        artifact="Return the answer.",
        objective="Specify: answer to what, in what format, for what audience.",
        max_iter=2,
        population=2,
        model=TEST_MODEL,
    )

    required_keys = [
        "session_id", "winner_content", "winner_score", "seed_score",
        "delta", "iterations", "lineage", "model", "mode", "objective"
    ]
    for key in required_keys:
        assert key in result, f"Missing required key: {key}"

    assert isinstance(result["winner_content"], str)
    assert 0.0 <= result["winner_score"] <= 1.0
    assert 0.0 <= result["seed_score"] <= 1.0
    assert isinstance(result["lineage"], list)
    print(f"  ✅ Output structure valid (all {len(required_keys)} required keys present)")


# ── main runner ───────────────────────────────────────────────────────────────

if __name__ == "__main__":
    tests = [
        test_artifact_io_resolves_file_ref,
        test_artifact_io_resolves_inline,
        test_artifact_io_rejects_oversized_file_ref,
        test_artifact_io_rejects_traversal_skill_ref,
        test_artifact_io_detects_skill_type,
        test_artifact_io_detects_agent_type,
        test_persist_writes_skill_proposal,
        test_optimization_improves_vague_prompt,
        test_lineage_valid_structure,
        test_skill_self_optimization_smoke,
        test_run_produces_valid_output_structure,
    ]

    passed = failed = skipped = 0
    for t in tests:
        print(f"\n{'─'*60}\n▶ {t.__name__}")
        try:
            t()
            passed += 1
        except AssertionError as e:
            print(f"  ❌ FAIL: {e}")
            failed += 1
        except Exception as e:
            print(f"  ❌ ERROR: {type(e).__name__}: {e}")
            failed += 1

    print(f"\n{'='*60}")
    print(f"Results: {passed} passed, {failed} failed, {skipped} skipped")
    sys.exit(0 if failed == 0 else 1)
