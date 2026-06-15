"""
artifact_io.py — resolve and load artifact inputs for gepa-optimize-anything

Supported reference formats:
  - Inline text (no prefix)       → used directly
  - file:/path/to/file            → read from disk
  - skill:slug                    → read from skills/{slug}/SKILL.md
  - memory:{artifact_id}          → fetch from Company OS memory API
  - http(s)://...                 → fetch URL content
"""

from __future__ import annotations

import os
import sys
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Optional

# ── helpers ───────────────────────────────────────────────────────────────────

REPO_ROOT = Path(__file__).resolve().parents[3]
SKILLS_DIR = REPO_ROOT / "skills"
HSM_CONSOLE_URL = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847")
MAX_ARTIFACT_BYTES = int(os.environ.get("GEPA_MAX_ARTIFACT_BYTES", str(2 * 1024 * 1024)))
MAX_REMOTE_ARTIFACT_BYTES = int(
    os.environ.get("GEPA_MAX_REMOTE_ARTIFACT_BYTES", str(2 * 1024 * 1024))
)


def resolve_artifact(ref: str, company_id: Optional[str] = None) -> tuple[str, str]:
    """
    Resolve an artifact reference to (content, source_label).
    Raises ValueError if the reference cannot be resolved.
    """
    if ref.startswith("file:"):
        path = Path(urllib.parse.unquote(ref[5:]))
        if not path.is_absolute():
            path = REPO_ROOT / path
        path = path.resolve()
        content = _read_text_capped(path, MAX_ARTIFACT_BYTES)
        return content, f"file:{_display_path(path)}"

    if ref.startswith("skill:"):
        slug = _safe_slug(ref[6:])
        skill_path = SKILLS_DIR / slug / "SKILL.md"
        if not skill_path.exists():
            # Also try agent_tools and company pack skills
            for base in [REPO_ROOT / "agent_tools", REPO_ROOT / ".agents" / "skills"]:
                alt = base / slug / "SKILL.md"
                if alt.exists():
                    skill_path = alt
                    break
            else:
                raise ValueError(f"Skill not found: {slug} (tried {skill_path})")
        content = _read_text_capped(skill_path.resolve(), MAX_ARTIFACT_BYTES)
        return content, f"skill:{slug}"

    if ref.startswith("memory:"):
        artifact_id = ref[7:]
        content = _fetch_memory_artifact(artifact_id, company_id)
        return content, f"memory:{artifact_id}"

    if ref.startswith(("http://", "https://")):
        with urllib.request.urlopen(ref, timeout=15) as resp:
            content = _read_response_text_capped(resp, MAX_REMOTE_ARTIFACT_BYTES)
        return content, f"url:{ref}"

    # Inline text
    return ref, "inline"


def detect_artifact_type(content: str, source_label: str) -> str:
    """Heuristically detect artifact type for default objective derivation."""
    label_lower = source_label.lower()

    if "SKILL.md" in source_label or label_lower.endswith("skill.md"):
        return "skill"
    if "AGENTS.md" in source_label or label_lower.endswith("agents.md"):
        return "agent"
    if any(source_label.endswith(ext) for ext in [".toml", ".yaml", ".yml", ".json"]):
        return "config"
    if any(source_label.endswith(ext) for ext in [".rs", ".py", ".ts", ".js", ".go"]):
        return "code"
    if source_label.endswith(".svg"):
        return "svg"

    # Inspect content for YAML frontmatter patterns common in SKILL.md / AGENTS.md
    first_500 = content[:500]
    if "---" in first_500 and any(
        kw in first_500 for kw in ["description:", "triggers:", "phases:", "skills:"]
    ):
        return "skill"
    if "---" in first_500 and "reportsTo:" in first_500:
        return "agent"
    if first_500.lstrip().startswith(("{", "[")):
        return "config"

    return "prompt"


def default_objective(artifact_type: str) -> str:
    defaults = {
        "skill": (
            "Improve trigger coverage so models select this skill reliably, "
            "clarify phase descriptions so agents execute them correctly, "
            "and tighten the input/output contract."
        ),
        "agent": (
            "Strengthen the DO/DON'T rules so the agent stays on task, "
            "clarify escalation paths, and make the persona more distinct."
        ),
        "prompt": (
            "Increase specificity and reduce ambiguity. Remove vague instructions. "
            "Ensure the model knows exactly what format and content to produce."
        ),
        "config": (
            "Ensure all required fields are present and valid. "
            "Add descriptive comments for non-obvious values. "
            "Flag any insecure defaults."
        ),
        "code": (
            "Improve correctness, reduce complexity, and add minimal necessary documentation. "
            "Eliminate dead code and repeated patterns."
        ),
        "svg": (
            "Improve visual clarity and reduce redundant path data. "
            "Ensure valid SVG structure."
        ),
    }
    return defaults.get(artifact_type, "Improve quality, specificity, and correctness.")


def _fetch_memory_artifact(artifact_id: str, company_id: Optional[str]) -> str:
    """Fetch artifact content from Company OS memory API."""
    import json

    if not company_id:
        company_id = os.environ.get("HSM_COMPANY_ID")
    if not company_id:
        raise ValueError(
            "memory: references require HSM_COMPANY_ID env var or --company-id flag"
        )

    url = (
        f"{HSM_CONSOLE_URL}/api/company/companies/{company_id}"
        f"/memory/artifacts/{artifact_id}"
    )
    req = urllib.request.Request(url, headers={"Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=15) as resp:
        data = json.loads(_read_response_text_capped(resp, MAX_REMOTE_ARTIFACT_BYTES))
    # The artifact content is typically in data["content"] or data["text"]
    content = data.get("content") or data.get("text") or json.dumps(data)
    if len(content.encode("utf-8")) > MAX_ARTIFACT_BYTES:
        raise ValueError(
            f"memory:{artifact_id} exceeded GEPA_MAX_ARTIFACT_BYTES "
            f"({MAX_ARTIFACT_BYTES} bytes)"
        )
    return content


def save_artifact(content: str, path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def _safe_slug(raw: str) -> str:
    slug = raw.strip("/")
    if not slug or Path(slug).is_absolute() or ".." in Path(slug).parts:
        raise ValueError(f"Invalid skill slug: {raw!r}")
    return slug


def _display_path(path: Path) -> str:
    try:
        return str(path.relative_to(REPO_ROOT))
    except ValueError:
        return str(path)


def _read_text_capped(path: Path, limit: int) -> str:
    if not path.exists():
        raise ValueError(f"Artifact file not found: {path}")
    if not path.is_file():
        raise ValueError(f"Artifact path is not a regular file: {path}")
    size = path.stat().st_size
    if size > limit:
        raise ValueError(f"Artifact file exceeds {limit} bytes: {path} ({size} bytes)")
    return path.read_text(encoding="utf-8")


def _read_response_text_capped(resp, limit: int) -> str:
    body = resp.read(limit + 1)
    if len(body) > limit:
        raise ValueError(f"Remote artifact exceeded {limit} bytes")
    return body.decode("utf-8", errors="replace")


if __name__ == "__main__":
    # Quick test
    if len(sys.argv) < 2:
        print("Usage: artifact_io.py <ref>")
        sys.exit(1)
    content, label = resolve_artifact(sys.argv[1])
    atype = detect_artifact_type(content, label)
    print(f"Source: {label}")
    print(f"Type:   {atype}")
    print(f"Length: {len(content)} chars")
    print(f"Default objective: {default_objective(atype)}")
