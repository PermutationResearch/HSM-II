---
name: predict-rlm
description: Plan and build an RLM (Recursive Language Model) with predict-rlm. Guides interactive planning (goals, inputs, outputs, skills, architecture) then implements code. Use when creating autonomous document/code analysis agents that need multi-step reasoning, tool use, and interpretable trajectories.
license: MIT
compatibility: Python 3.11+ with PyPI packages predict-rlm and dspy; DSPy LM via LiteLLM-compatible endpoints. RLM outer loop runs in a Pyodide/WASM sandbox — only Pyodide-compatible wheels or host-side tools.
metadata:
  category: mlops
  tags: "rlm,dspy,predict-rlm,agent-building,document-analysis,recursive-lm,code-analysis"
  adapted-from: "Trampoline-AI/predict-rlm"
  related-skills: "dspy,llama-cpp,hermes-main/mlops/research/dspy"
---

# Build an RLM with predict-rlm

An **RLM (Recursive Language Model)** is a callable, pre-configured agent that:

- Explores large inputs (documents, datasets, codebases) selectively
- Writes and executes Python in a sandboxed **Pyodide/WASM** REPL
- Calls tools and sub-LMs via `predict()` for perception and extraction
- Iterates until the task completes with **interpretable trajectories**

Unlike a chat agent, an RLM is a **function**: you define typed inputs and outputs, attach skills/tools, then call it from your code for structured results (not conversational turns).

**Upstream:** [Trampoline-AI/predict-rlm](https://github.com/Trampoline-AI/predict-rlm) (concepts and APIs may evolve — verify against current docs).

---

## HSM-II / Company OS and Hermes

This repo discovers `**/SKILL.md` under `<HSMII_HOME>/skills` and **`HSM_SKILL_EXTERNAL_DIRS`** (comma-separated). `bash scripts/company-os-up.sh` **prepends** `<repo>/skills` when that path is not already listed, so workforce agents and `hsm_console` see slug **`predict-rlm`** without copying files into `~/.hsmii/skills`.

**Model and provider wiring (pick what matches your runtime):**

| Source | Typical env vars |
|--------|-------------------|
| Hermes Agent (when set by the host) | `HERMES_MODEL`, `HERMES_PROVIDER`, provider API keys |
| Company console / `hsm_console` worker | `HSM_AGENT_CHAT_MODEL`, `OPENROUTER_API_KEY`, `OPENROUTER_API_BASE` (or your provider’s base URL + key) |
| Hermes config file | `~/.hermes/config.yaml` — `model.default`, `model.base_url`, `providers.*.api_key` |

Default generated services should: **prefer `HERMES_*` when present**, else **fall back to OpenRouter-style vars** above, else **read `~/.hermes/config.yaml`** if you ship that integration.

**Catalog tools:** `skills_list`, `skill_md_read` (this file), `skill_resource_read` for `references/` under this skill folder.

---

## Phase 1 — Plan

Track steps in your agent’s task list or `tasks/todo.md` (repo convention). Work **interactively** — confirm each subsection with the user before moving on.

### Step 1 — Goal definition

Ask:

- What is the desired outcome? What does success look like?
- What is the input material? (documents, code, APIs, etc.)
- What should the output look like? (Pydantic model, files, reports)

**RLM is a good fit when:**

- Input is large and needs selective exploration
- Task is multi-step with tools (extract → transform → validate)
- State-changing actions (redaction, form filling, generation)
- Many parallel sub-LM calls over items
- File-to-file transformations

**Not a fit:** single-shot completion, trivial scripts, or one HTTP call — suggest a simpler approach.

### Step 2 — Input design

For each input: **name**, **type** (`File`, `list[File]`, `str`, Pydantic model), **description**, **source**.

Principles:

- Large blobs (PDFs, images, tables) should be **`File`** handles so the RLM keeps context small
- Metadata (paths, flags) can be strings or small models
- Use `list[File]` when count varies

### Step 3 — Output design

Structured outputs should be **specific** Pydantic models with `Field(description=...)`. Ask which fields users check first, derived metrics, and whether binary outputs (`File`) are required.

### Step 4 — Research (autonomous)

Tell the user you are researching, then:

1. Find Python packages for the domain (graphs, parsing, etc.).
2. **Pyodide compatibility:** sandbox is WASM — pure-Python wheels or [Pyodide built-in packages](https://pyodide.org/en/stable/usage/packages-in-pyodide.html). Flag C extensions without Emscripten builds.
3. **Network:** list domains for `allowed_domains` on `PredictRLM` if the RLM must fetch URLs.
4. **Host-side tools:** native binaries, heavy CPU, secrets, DB — expose as **host** callables, not sandbox code.
5. **Built-in predict-rlm skills:** `pdf` (PyMuPDF), `spreadsheet` (openpyxl/pandas), `docx` (python-docx) — prefer these before custom micropip unless you verified wheels.

Report back with feasibility and blockers.

### Step 5 — Skill design

List built-in skills and rationale. For **custom** `Skill()` entries: name, instructions (prompt injection), PyPI `packages` (Pyodide-safe), `modules` to mount, and **host** `tools` with clear docstrings (the RLM reads docstrings to know how to call them).

### Step 6 — Strategy and architecture

Draft the **signature class docstring** as the playbook: survey inputs → gather evidence (`predict`, skills, tools) → synthesize → emit outputs / files.

Choose **single RLM** vs **chained** stages (different skill sets, iteration budgets, or sub-LM cost).

Estimate `max_iterations`, `allowed_domains`, and whether `sub_lm` should be a smaller/faster model than the outer `lm`.

### Feasibility checklist

- [ ] Packages are Pyodide-safe or isolated in host tools
- [ ] Network domains whitelisted when needed
- [ ] Host tools defined for WASM-incompatible work
- [ ] Iteration budget realistic (often under 50 per stage)
- [ ] Chunking strategy for huge inputs
- [ ] Output schema is concrete enough for reliable extraction

### Plan artifact

Write an approved plan to the workspace (path agreed with the user), including:

1. Overview — what, why, workflow
2. File manifest
3. Input / output Pydantic code
4. `signature.py` with strategy docstring
5. Skills configuration (built-ins + custom + host tools)
6. Service wiring (single or chained)
7. Risks and alternatives
8. LM notes — Hermes vs HSM-II env vs explicit `dspy.LM`

Get explicit user approval before Phase 2.

---

## Phase 2 — Build

Create a package directory (example `my_rlm/`):

```text
my_rlm/
├── __init__.py       # Public exports
├── schema.py         # Pydantic inputs + outputs
├── signature.py      # dspy.Signature + strategy docstring
├── service.py        # PredictRLM wiring + LM factory
└── skills.py         # Optional custom Skill() definitions
```

### schema.py

Use Pydantic v2 models with rich `Field(description=...)`. Keep types JSON-friendly for tracing.

### signature.py

The class **docstring** is high-leverage system guidance for the outer LM. Bind inputs with `dspy.InputField` / `dspy.OutputField` and import `File` from `predict_rlm` when needed.

### service.py — wiring

```python
import os
from pathlib import Path

import dspy
import yaml
from predict_rlm import File, PredictRLM
from predict_rlm.skills import pdf as pdf_skill

from .schema import DocumentAnalysis
from .signature import AnalyzeDocuments


def get_hermes_config() -> dict:
    config_path = Path.home() / ".hermes" / "config.yaml"
    if config_path.exists():
        with open(config_path, encoding="utf-8") as f:
            return yaml.safe_load(f) or {}
    return {}


def get_runtime_lm() -> dspy.LM:
    """Hermes env → HSM-II OpenRouter-style env → Hermes YAML."""
    model = os.getenv("HERMES_MODEL") or os.getenv("HSM_AGENT_CHAT_MODEL")
    provider = (os.getenv("HERMES_PROVIDER") or "openrouter").lower()

    if model and os.getenv("HERMES_MODEL"):
        # Hermes-injected: mirror the user's skill (Fireworks / OpenRouter / Anthropic / OpenAI).
        kwargs: dict = {}
        if provider == "fireworks":
            kwargs = {
                "api_key": os.getenv("FIREWORKS_API_KEY"),
                "base_url": os.getenv("FIREWORKS_BASE_URL", "https://api.fireworks.ai/inference/v1"),
            }
        elif provider == "openrouter":
            kwargs = {
                "api_key": os.getenv("OPENROUTER_API_KEY"),
                "base_url": os.getenv("OPENROUTER_API_BASE", "https://openrouter.ai/api/v1"),
            }
        elif provider == "anthropic":
            kwargs = {"api_key": os.getenv("ANTHROPIC_API_KEY")}
        elif provider == "openai":
            kwargs = {"api_key": os.getenv("OPENAI_API_KEY")}
        return dspy.LM(model=model, **kwargs)

    if model and os.getenv("OPENROUTER_API_KEY"):
        return dspy.LM(
            model=model,
            api_key=os.getenv("OPENROUTER_API_KEY"),
            base_url=os.getenv("OPENROUTER_API_BASE", "https://openrouter.ai/api/v1"),
        )

    # Fallback: Hermes YAML (see original Trampoline/Hermes skill for full branch logic).
    cfg = get_hermes_config()
    m = cfg.get("model", {})
    model = m.get("default", "openai/gpt-4o")
    base_url = m.get("base_url", "") or ""
    # …map providers as in your deployment…
    return dspy.LM(model=model)


class DocumentAnalyzer(dspy.Module):
    def __init__(
        self,
        lm: dspy.LM | None = None,
        sub_lm: dspy.LM | None = None,
        max_iterations: int = 30,
        verbose: bool = False,
        debug: bool = False,
    ):
        self.lm = lm or get_runtime_lm()
        self.sub_lm = sub_lm or self.lm
        self.max_iterations = max_iterations
        self.verbose = verbose
        self.debug = debug

    async def aforward(self, documents: list[File], criteria: str | None = None) -> DocumentAnalysis:
        signature = AnalyzeDocuments
        if criteria:
            signature = AnalyzeDocuments.with_instructions(
                AnalyzeDocuments.instructions
                + "\n\n# Additional Criteria\n\n"
                + criteria.strip()
            )
        predictor = PredictRLM(
            signature,
            lm=self.lm,
            sub_lm=self.sub_lm,
            skills=[pdf_skill],
            max_iterations=self.max_iterations,
            verbose=self.verbose,
            debug=self.debug,
        )
        result = await predictor.acall(documents=documents)
        return result.analysis
```

**Multiple skills and host tools:**

```python
from predict_rlm.skills import spreadsheet as spreadsheet_skill

predictor = PredictRLM(
    MySignature,
    lm=lm,
    sub_lm=sub_lm,
    skills=[pdf_skill, spreadsheet_skill],
    tools={"fetch_exchange_rate": fetch_exchange_rate},
    max_iterations=30,
    allowed_domains=["api.example.com"],
)
```

**Chaining:**

Run `PredictRLM` for extraction, then a second instance for synthesis, passing structured outputs forward.

### skills.py (optional)

Wrap domain instructions in `Skill(name=..., instructions=..., packages=[...], modules=[...], tools={...})`.

---

## Report generation from structured output

RLMs return structured models; add a plain Python presenter when you need a polished Markdown or HTML report. Implement helpers (date sort, bucketing) beside your output model, then a `generate_markdown_report(result: MyModel, title: str | None = None) -> str` that never calls an LLM — deterministic formatting only.

---

## Architecture reference

**Outer LM** writes/executes sandbox Python and orchestrates iterations. **Sub-LM** (`predict(...)`) handles perception-heavy slices (e.g. images → typed fields) in fresh context.

**`File` handles:** `File(path="/abs/path.pdf")` mounts under `/sandbox/input/{field}/` for inputs; output `File` fields map to `/sandbox/output/{field}/`.

**`PredictRLM` (typical kwargs):** `signature`, `lm`, `sub_lm`, `max_iterations`, `max_llm_calls`, `verbose`, `tools`, `allowed_domains`, `skills`, `debug`, `output_dir`.

**Sandbox constraints:** no arbitrary subprocess, no undeclared network, prefer whitelisted domains, no unsupported native modules unless provided via host tools.

**Key imports:**

```python
from predict_rlm import PredictRLM, Skill, File
from predict_rlm.skills import pdf, spreadsheet, docx
```

**In-sandbox perception (illustrative):**

```python
result = await predict(
    "image: dspy.Image -> items: list[Item]",
    instructions="Extract all line items from this invoice page",
    image=page_image,
)
```

---

## Verification

- `pip install predict-rlm dspy` in the target environment
- Unit-test LM factory without calling paid APIs (mock `dspy.LM`)
- Dry-run on a tiny PDF or fixture with `max_iterations` low
- For Company OS: restart `hsm_console` after changing `HSM_SKILL_EXTERNAL_DIRS`; confirm `skills_list` contains `predict-rlm`

---

## Extra templates

Longer copy-paste blocks (extended `get_hermes_lm`, Markdown report tables, and chaining snippets) live beside this skill as **`references/TEMPLATES.md`** — load with `skill_resource_read` (`slug`: `predict-rlm`, `relative_path`: `references/TEMPLATES.md`) when you want the full prose from the upstream playbook without inflating the main `SKILL.md` body.
