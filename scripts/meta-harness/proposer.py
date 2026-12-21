"""
proposer.py — Automated GEPA-style proposer that turns failure taxonomy into harness mutations.

DSPy-inspired: each "program" is a prompt template; optimization = mutate prompts toward
the Pareto frontier (score × latency × cost). Every applied mutation goes into the
improvement memory (improvement_memory.py) with its reason and prediction, and its
measured effect once evaluated, better or worse.

Architecture:
  ┌──────────────┐     ┌────────────────┐     ┌──────────────────┐
  │ Failure      │ ──► │ Proposer LLM   │ ──► │ Code Mutation    │
  │ Taxonomy     │     │ (generates     │     │ (applied to      │
  │ + Harness    │     │  edit proposal)│     │  harness files)  │
  └──────────────┘     └────────────────┘     └──────────────────┘
          ▲                    ▲                       │
          │                    │ reads all of it       ▼
          │            ┌──────────────┐  attempt  ┌──────────────────┐
          │            │ Improvement  │ ◄──────── │ Eval result      │
          └─────────── │ Memory       │  outcome  │ (next iteration) │
                       └──────────────┘           └──────────────────┘

Mutation types (inspired by GEPA genetic operators):
  - PROMPT_INJECT: Add/modify instruction in system prompt
  - CONTEXT_EXPAND: Add more context to the bundle (tools, examples)
  - PARAM_CONSTRAIN: Add validation/schema constraints to tool params
  - TEMPERATURE_SHIFT: Adjust model temperature for exploration/exploitation
  - FEW_SHOT_ADD: Inject a worked example into the prompt

Usage:
    # Automatic mode (called by meta_harness.py when --auto-propose is set):
    python proposer.py --taxonomy path/to/failure_taxonomy.json \
                       --harness path/to/agent-chat-stream-server.ts \
                       --output path/to/mutation.json

    # With LLM (default when OPENROUTER_API_KEY is set):
    python proposer.py --taxonomy ... --harness ... --output ...

    # Without LLM (template-based, deterministic):
    python proposer.py --taxonomy ... --harness ... --output ... --no-llm
"""

from __future__ import annotations

import difflib
import json
import math
import os
import re
import sys
import time
from dataclasses import dataclass
from enum import Enum
from pathlib import Path
from typing import Any, Optional

from improvement_memory import load as load_memory, record_attempt, render as render_memory

MAX_HARNESS_FILE_BYTES = 2 * 1024 * 1024


# ── Mutation types ───────────────────────────────────────────────────────────

class MutationType(str, Enum):
    PROMPT_INJECT = "PROMPT_INJECT"
    CONTEXT_EXPAND = "CONTEXT_EXPAND"
    PARAM_CONSTRAIN = "PARAM_CONSTRAIN"
    TEMPERATURE_SHIFT = "TEMPERATURE_SHIFT"
    FEW_SHOT_ADD = "FEW_SHOT_ADD"


# Map failure type → most likely mutation type (GEPA selection pressure)
FAILURE_TO_MUTATION: dict[str, list[MutationType]] = {
    "TOOL_INACTION": [MutationType.PROMPT_INJECT, MutationType.FEW_SHOT_ADD],
    "TOOL_SELECTION": [MutationType.CONTEXT_EXPAND, MutationType.FEW_SHOT_ADD],
    "TOOL_PARAM_HALLUC": [MutationType.PARAM_CONSTRAIN, MutationType.CONTEXT_EXPAND],
    "CONTEXT_LOSS": [MutationType.PROMPT_INJECT, MutationType.CONTEXT_EXPAND],
    "REASONING_FAILURE": [MutationType.PROMPT_INJECT, MutationType.FEW_SHOT_ADD],
    "TIMEOUT_INFRA": [MutationType.TEMPERATURE_SHIFT],  # reduce complexity
    "PARTIAL_SUCCESS": [MutationType.PROMPT_INJECT, MutationType.FEW_SHOT_ADD],
}


@dataclass
class Mutation:
    """A single proposed change to the harness."""
    mutation_type: MutationType
    target_file: str
    target_function: str  # e.g. "buildSystemPrompt", "workerCompanionSystemPrompt"
    description: str
    hypothesis: str  # what we expect to improve
    old_text: str  # text to find (for search-and-replace)
    new_text: str  # replacement text
    confidence: float = 0.5
    failure_type: str = ""  # which failure this addresses
    predicted_delta: Optional[float] = None  # expected change in mean score, before it is measured

    def to_dict(self) -> dict:
        return {
            "mutation_type": self.mutation_type.value,
            "target_file": self.target_file,
            "target_function": self.target_function,
            "description": self.description,
            "hypothesis": self.hypothesis,
            "old_text": self.old_text,
            "new_text": self.new_text,
            "confidence": self.confidence,
            "failure_type": self.failure_type,
            "predicted_delta": self.predicted_delta,
        }


@dataclass
class Proposal:
    """A complete proposal: one or more mutations + metadata."""
    candidate_id: str
    mutations: list[Mutation]
    taxonomy_summary: dict
    expected_improvement: str
    generation: int = 0  # GEPA generation counter

    def to_dict(self) -> dict:
        return {
            "candidate_id": self.candidate_id,
            "mutations": [m.to_dict() for m in self.mutations],
            "taxonomy_summary": self.taxonomy_summary,
            "expected_improvement": self.expected_improvement,
            "generation": self.generation,
        }



# ── Template-based proposer (no LLM needed) ─────────────────────────────────

# Pre-built mutation templates for each failure type.
# These are the "DSPy programs" — structured prompt templates that get applied.

TEMPLATES: dict[str, dict[str, str]] = {
    "TOOL_INACTION": {
        "target_function": "buildSystemPrompt",
        "description": "Add explicit tool-use instruction to system prompt",
        "hypothesis": "Agent is not calling tools because system prompt doesn't emphasize tool usage",
        "injection": (
            "\n\nIMPORTANT: You MUST use your available tools to complete tasks. "
            "Do NOT answer from knowledge alone — always verify by calling the appropriate tool first. "
            "Available tools include: company_task_create, company_task_update, company_memory_search, "
            "company_memory_append, company_tool_call, stigmergic_note_create. "
            "Call at least one tool before responding."
        ),
    },
    "TOOL_SELECTION": {
        "target_function": "buildCompactedContextBundle",
        "description": "Add tool catalog with descriptions to context bundle",
        "hypothesis": "Agent picks wrong tools because it lacks tool descriptions in context",
        "injection": (
            "\n\n## Tool Catalog\n"
            "Use ONLY these tools for the following purposes:\n"
            "- company_task_create: Create a new task (for triage, assignments, incidents)\n"
            "- company_task_update: Update task state, priority, assignment\n"
            "- company_memory_search: Search organizational knowledge base\n"
            "- company_memory_append: Store new information to knowledge base\n"
            "- company_tool_call: Execute a registered company tool by tool_key\n"
            "- stigmergic_note_create: Leave a coordination note on a task\n"
            "- finalize_response: Complete your turn with a final answer\n"
        ),
    },
    "TOOL_PARAM_HALLUC": {
        "target_function": "buildCompactedContextBundle",
        "description": "Inject real tool_keys from company catalog as context",
        "hypothesis": "Agent hallucinates tool_keys because it doesn't have the real catalog",
        "injection": (
            "\n\n## Valid tool_keys (ONLY use these exact values):\n"
            "{{TOOL_KEYS_PLACEHOLDER}}\n"
            "NEVER invent a tool_key — if unsure, use company_memory_search to find it first."
        ),
    },
    "CONTEXT_LOSS": {
        "target_function": "buildSystemPrompt",
        "description": "Add grounding instruction to system prompt",
        "hypothesis": "Agent retrieves context but doesn't use it in final answer",
        "injection": (
            "\n\nGROUNDING RULE: When you search memory or retrieve information, "
            "you MUST cite and incorporate the retrieved content in your final response. "
            "Never ignore tool results — they contain the authoritative answer."
        ),
    },
    "REASONING_FAILURE": {
        "target_function": "buildSystemPrompt",
        "description": "Add chain-of-thought instruction",
        "hypothesis": "Agent gets correct data but draws wrong conclusions",
        "injection": (
            "\n\nBefore finalizing your response, think step-by-step:\n"
            "1. What did the tools return?\n"
            "2. What does this data mean for the user's question?\n"
            "3. Is my conclusion supported by the evidence?\n"
            "Only call finalize_response after verifying your reasoning."
        ),
    },
    "TIMEOUT_INFRA": {
        "target_function": "buildSystemPrompt",
        "description": "Simplify prompt to reduce token count and processing time",
        "hypothesis": "Agent times out because prompt is too complex for free-tier model",
        "injection": (
            "\n\nBe concise. Complete the task in as few steps as possible. "
            "Call the most relevant tool immediately — do not deliberate."
        ),
    },
    "PARTIAL_SUCCESS": {
        "target_function": "buildSystemPrompt",
        "description": "Add completeness check instruction",
        "hypothesis": "Agent completes some KPI checks but misses others",
        "injection": (
            "\n\nCOMPLETENESS: Before finalizing, verify you have addressed ALL aspects of the task. "
            "If the task involves creating something, verify it exists. "
            "If it involves assigning, verify the assignment. "
            "Check every requirement before responding."
        ),
    },
}


def generate_template_mutation(
    failure_type: str,
    harness_code: str,
    taxonomy: dict,
) -> Optional[Mutation]:
    """Generate a mutation from templates (no LLM needed)."""
    template = TEMPLATES.get(failure_type)
    if not template:
        return None

    target_fn = template["target_function"]
    injection = template["injection"]

    # Find the target function in the harness code
    # Look for the function definition and inject after the opening
    pattern = rf"(function\s+{target_fn}\s*\([^)]*\)[^{{]*\{{)"
    match = re.search(pattern, harness_code)

    if not match:
        # Try arrow function or method pattern
        pattern = rf"({target_fn}\s*[:=]\s*(?:async\s+)?(?:function)?\s*\([^)]*\)[^{{]*\{{)"
        match = re.search(pattern, harness_code)

    if not match:
        # Fallback: inject as a constant that gets referenced
        # Find a suitable injection point (after imports)
        lines = harness_code.splitlines()
        inject_line = 0
        for i, line in enumerate(lines):
            if line.startswith("export") or line.startswith("async function") or line.startswith("function"):
                inject_line = i
                break

        if inject_line > 0:
            old_text = lines[inject_line]
            new_text = f'// [PROPOSER] Injection for {failure_type}:\nconst PROPOSER_INJECTION_{failure_type} = `{injection.strip()}`;\n\n{old_text}'
            return Mutation(
                mutation_type=MutationType.PROMPT_INJECT,
                target_file="agent-chat-stream-server.ts",
                target_function=target_fn,
                description=template["description"],
                hypothesis=template["hypothesis"],
                old_text=old_text,
                new_text=new_text,
                confidence=0.4,
                failure_type=failure_type,
            )
        return None

    # Inject the new text right after the function opens
    # Look for the first string template literal or return statement
    fn_start = match.end()
    # Find the first backtick template or string concatenation after function start
    next_100_chars = harness_code[fn_start:fn_start + 500]

    # Strategy: find `return ` or first template literal and prepend
    ret_match = re.search(r"(return\s+[`\"\'])", next_100_chars)
    if ret_match:
        inject_point = fn_start + ret_match.start()
        old_snippet = harness_code[inject_point:inject_point + 80]
        # We'll prepend a comment + the injection as a concatenated string
        return Mutation(
            mutation_type=MutationType.PROMPT_INJECT,
            target_file="agent-chat-stream-server.ts",
            target_function=target_fn,
            description=template["description"],
            hypothesis=template["hypothesis"],
            old_text=old_snippet,
            new_text=f"// [PROPOSER] {failure_type} fix:\n  const _proposer_{failure_type.lower()} = `{injection.strip()}`;\n  {old_snippet}",
            confidence=0.5,
            failure_type=failure_type,
        )

    return None


# ── Trajectory extraction (Continual Harness process-reward signal) ───────────

def extract_trajectory_summary(ndjson_lines: list[dict], max_events: int = 30) -> str:
    """
    Extract a human-readable trajectory from the NDJSON trace.

    This is the "process reward signal" from Continual Harness (Karten et al., 2026):
    the teacher model sees exactly what the agent did (tool calls, params, responses)
    so it can generate precise corrections rather than generic advice.
    """
    events: list[str] = []
    tool_calls_seen: list[dict] = []
    final_answer = ""
    errors: list[str] = []

    for line in ndjson_lines:
        t = line.get("type", "")

        if t == "error":
            msg = str(line.get("message") or line.get("error") or "")[:100]
            errors.append(f"ERROR: {msg}")

        elif t in ("runtime", "runtime_raw"):
            payload = line.get("payload") or {}
            ev = (payload.get("event_type") or "").strip()

            if ev == "tool_start":
                name = payload.get("tool_name") or "unknown"
                params = payload.get("tool_input") or payload.get("params") or {}
                if isinstance(params, str):
                    try:
                        params = json.loads(params)
                    except Exception:
                        params = {"raw": params[:200]}
                # Truncate large params
                param_str = json.dumps(params, default=str)
                if len(param_str) > 200:
                    param_str = param_str[:200] + "..."
                tool_calls_seen.append({"name": name, "params": param_str})
                events.append(f"TOOL_CALL: {name}({param_str})")

            elif ev in ("tool_complete", "tool_end"):
                result = payload.get("result") or payload.get("output") or ""
                if isinstance(result, dict):
                    result = json.dumps(result, default=str)
                result_str = str(result)[:300]
                events.append(f"TOOL_RESULT: {result_str}")

            elif ev == "loop_iteration":
                events.append("LOOP_ITERATION")

        elif t == "done":
            reply = line.get("reply", "")
            if isinstance(reply, str) and reply.strip():
                final_answer = reply[:500]
                events.append(f"FINAL_ANSWER: {final_answer}")

        elif t == "final_answer":
            msg = (line.get("payload") or {}).get("message", "")
            if isinstance(msg, str) and msg:
                final_answer = msg[:500]
                events.append(f"FINAL_ANSWER: {final_answer}")

        elif t == "stream_event":
            ev = line.get("event") or {}
            if ev.get("type") == "content_block_delta":
                delta = ev.get("delta") or {}
                if delta.get("type") == "text_delta":
                    text = delta.get("text", "")
                    if text and not final_answer:
                        final_answer += text

    # Trim to max_events most informative
    if len(events) > max_events:
        # Keep first 5, last 10, sample middle
        events = events[:5] + ["... (truncated) ..."] + events[-10:]

    summary_parts = []
    if errors:
        summary_parts.append("Errors encountered:\n  " + "\n  ".join(errors[:5]))
    if events:
        summary_parts.append("Execution trace:\n  " + "\n  ".join(events))
    else:
        summary_parts.append("Execution trace: EMPTY (no tool calls, no output)")
    if tool_calls_seen:
        summary_parts.append(f"Tools called: {[t['name'] for t in tool_calls_seen]}")
    else:
        summary_parts.append("Tools called: NONE")
    if final_answer:
        summary_parts.append(f"Final answer ({len(final_answer)} chars): {final_answer[:200]}")
    else:
        summary_parts.append("Final answer: NONE (agent produced no output)")

    return "\n\n".join(summary_parts)


def build_trajectory_context(
    classifications: list[dict],
    logs_dir: Path,
    max_traces: int = 3,
) -> str:
    """
    Load actual NDJSON traces for the worst-performing tasks and extract trajectories.

    This gives the teacher model concrete examples of failure:
    "Here's what the agent actually did → here's what it should have done."
    """
    # Sort by score (worst first) and take top N
    failed = [c for c in classifications if c.get("failure_type") != "PASS"]
    failed.sort(key=lambda c: c.get("evidence", {}).get("kpi_score", 0))
    worst = failed[:max_traces]

    if not worst:
        return ""

    traces: list[str] = []
    for c in worst:
        label = c.get("label", "unknown")
        agent = c.get("agent", "unknown")
        failure_type = c.get("failure_type", "")
        scorer = c.get("scorer", "") or c.get("evidence", {}).get("scorer", "")

        # Try to load the NDJSON log for this task
        # Log files are named like: {label}_{persona}.ndjson or turn_{idx}.ndjson
        ndjson_lines = []
        if logs_dir.exists():
            # Search for matching log file
            for log_file in logs_dir.glob("*.ndjson"):
                if label in log_file.name or agent in log_file.name:
                    try:
                        lines_raw = log_file.read_text().strip().splitlines()
                        ndjson_lines = [json.loads(l) for l in lines_raw if l.strip()]
                    except Exception:
                        pass
                    break

        trajectory = extract_trajectory_summary(ndjson_lines) if ndjson_lines else "(no trace available)"

        traces.append(
            f"### Failed task: {label} (agent: {agent})\n"
            f"Failure type: {failure_type}\n"
            f"Scorer: {scorer}\n"
            f"Trajectory:\n{trajectory}"
        )

    return "\n\n---\n\n".join(traces)


# ── LLM-based proposer ───────────────────────────────────────────────────────

def build_proposer_llm_prompt(
    taxonomy: dict,
    harness_excerpt: str,
    memory_text: str,
    generation: int,
    trajectory_context: str = "",
) -> str:
    """Build the prompt for the LLM proposer (trajectory-aware, with the whole improvement memory)."""
    dominant = taxonomy.get("dominant_failure", "UNKNOWN")
    counts = taxonomy.get("summary", {}).get("failure_type_counts", {})
    interventions = taxonomy.get("intervention_priority", [])

    memory_section = ""
    if memory_text:
        memory_section = (
            f"\n\n{memory_text}\n\n"
            "Do not repeat a change that regressed for the same root cause on the same model. "
            "When the memory shows why a change was made, say in your hypothesis whether that reason still holds.\n"
        )

    trajectory_section = ""
    if trajectory_context:
        trajectory_section = f"""
## Agent trajectories (what actually happened — process reward signal)

These are real execution traces from the worst-performing tasks. Study them to understand
exactly WHERE the agent went wrong — then propose a fix that addresses the root cause.

{trajectory_context}

## Trajectory analysis instructions:
- If the trace is EMPTY (no tool calls): the agent never started executing. Fix the system prompt.
- If tools were called but WRONG ones: the agent needs better tool descriptions or few-shot examples.
- If the right tool was called with WRONG params: add parameter constraints or inject valid values.
- If tools returned data but the FINAL ANSWER ignores it: add grounding/citation instructions.
- If the answer is present but INCOMPLETE: add completeness verification step.
- Generate a "correct" tool sequence the agent SHOULD have followed, then embed it as a few-shot example.
"""

    return f"""You are an automated prompt optimization agent (generation {generation}).
You implement the Continual Harness pattern (Karten et al., 2026): you observe agent
trajectories, identify failure modes, and propose targeted harness edits that will
produce better behavior on the next evaluation cycle.

Your job: propose ONE targeted code edit to the harness that will improve agent performance.

## Current failure analysis

Dominant failure: {dominant} ({counts.get(dominant, 0)} tasks affected)
All failures: {json.dumps(counts, indent=2)}
Priority interventions: {json.dumps(interventions, indent=2)}

## Failure type definitions:
- TOOL_INACTION: Agent calls zero tools. Fix: make system prompt demand tool usage.
- TOOL_SELECTION: Agent calls wrong tools. Fix: inject tool catalog with descriptions.
- TOOL_PARAM_HALLUC: Agent hallucinates tool params. Fix: inject valid param values.
- CONTEXT_LOSS: Agent retrieves data but ignores it. Fix: add grounding instruction.
- REASONING_FAILURE: Agent has data but wrong conclusion. Fix: add chain-of-thought.
- TIMEOUT_INFRA: Agent times out. Fix: simplify prompt, reduce steps.
{memory_section}
{trajectory_section}

## Current harness code (relevant sections):

{harness_excerpt[:3000]}

## Rules:
1. Change ONE thing at a time — smallest possible edit for maximum signal
2. Target the dominant failure type first
3. If you have trajectory data, use it to generate SPECIFIC fixes (not generic advice)
4. Prefer injecting a worked example (FEW_SHOT_ADD) when you can construct the correct tool sequence
5. Edits must be valid TypeScript (the file is .ts)
6. Return a JSON object with the mutation spec

## Output format (JSON only, no markdown):
{{
  "mutation_type": "PROMPT_INJECT|CONTEXT_EXPAND|PARAM_CONSTRAIN|TEMPERATURE_SHIFT|FEW_SHOT_ADD",
  "target_function": "buildSystemPrompt|buildCompactedContextBundle|workerCompanionSystemPrompt",
  "description": "One sentence describing what this mutation does",
  "hypothesis": "One sentence: what metric will improve and why",
  "predicted_delta": 0.05,
  "old_text": "exact text to find in the harness (enough context to be unique)",
  "new_text": "replacement text (the edit)",
  "correct_tool_sequence": ["tool1", "tool2", "finalize_response"]
}}

`predicted_delta` is your prediction of the change in mean score (scores run from 0 to 1)
on the next evaluation. It is recorded before that evaluation and compared with the result.

The `correct_tool_sequence` field is optional — include it when you can infer what the
agent SHOULD have done.
"""


def parse_predicted_delta(value: Any) -> Optional[float]:
    """The proposer's predicted score change, or None when it gave no usable number."""
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        return None
    return float(value)


async def propose_with_llm(
    taxonomy: dict,
    harness_excerpt: str,
    memory_text: str,
    generation: int,
    trajectory_context: str = "",
) -> Optional[Mutation]:
    """Call OpenRouter LLM to generate a mutation proposal (trajectory-aware)."""
    import httpx

    api_key = (
        os.environ.get("OPENROUTER_API_KEY")
        or os.environ.get("HSM_OPENROUTER_API_KEY")
        or ""
    ).strip()
    if not api_key:
        return None

    model = os.environ.get("HSM_PROPOSER_MODEL", "openai/gpt-4o-mini")
    base_url = (os.environ.get("OPENROUTER_API_BASE") or "https://openrouter.ai/api/v1").rstrip("/")

    prompt = build_proposer_llm_prompt(taxonomy, harness_excerpt, memory_text, generation, trajectory_context)

    async with httpx.AsyncClient(timeout=60.0) as client:
        resp = await client.post(
            f"{base_url}/chat/completions",
            headers={
                "Authorization": f"Bearer {api_key}",
                "Content-Type": "application/json",
                "HTTP-Referer": "https://hsm.ai",
            },
            json={
                "model": model,
                "messages": [
                    {"role": "system", "content": "You are a prompt optimization agent. Return ONLY valid JSON, no markdown."},
                    {"role": "user", "content": prompt},
                ],
                "temperature": 0.7 + (generation * 0.05),  # GEPA: increase exploration over generations
                "max_tokens": 2000,
            },
        )

        if resp.status_code != 200:
            print(f"[proposer] LLM error: {resp.status_code} {resp.text[:200]}", file=sys.stderr)
            return None

        data = resp.json()
        content = data.get("choices", [{}])[0].get("message", {}).get("content", "")

        # Parse JSON from response (might be wrapped in markdown)
        content = content.strip()
        if content.startswith("```"):
            content = re.sub(r"^```\w*\n?", "", content)
            content = re.sub(r"\n?```$", "", content)

        try:
            obj = json.loads(content)
        except json.JSONDecodeError:
            # Try to extract JSON from the response
            match = re.search(r"\{[^{}]*\}", content, re.DOTALL)
            if match:
                try:
                    obj = json.loads(match.group())
                except json.JSONDecodeError:
                    print("[proposer] Could not parse LLM response as JSON", file=sys.stderr)
                    return None
            else:
                return None

        return Mutation(
            mutation_type=MutationType(obj.get("mutation_type", "PROMPT_INJECT")),
            target_file="agent-chat-stream-server.ts",
            target_function=obj.get("target_function", "buildSystemPrompt"),
            description=obj.get("description", "LLM-proposed mutation"),
            hypothesis=obj.get("hypothesis", "Should improve score"),
            old_text=obj.get("old_text", ""),
            new_text=obj.get("new_text", ""),
            confidence=0.6,
            failure_type=taxonomy.get("dominant_failure", ""),
            predicted_delta=parse_predicted_delta(obj.get("predicted_delta")),
        )


class HarnessCheckpoint:
    """Owns the bytes of the one harness file a run edits, so an edit can be undone exactly.

    Pure file operations. `accept()` adopts what is on disk now, `reject()` puts the
    last accepted bytes back, `restore_original()` puts the starting bytes back.
    """

    def __init__(self, path: Path) -> None:
        self.path = path
        self.original = path.read_bytes()
        self.accepted = self.original

    def accept(self) -> None:
        self.accepted = self.path.read_bytes()

    def reject(self) -> None:
        self.path.write_bytes(self.accepted)

    def restore_original(self) -> None:
        self.path.write_bytes(self.original)

    def accepted_patch(self) -> str:
        """Unified diff from the original to the last accepted bytes; "" when nothing was accepted."""
        if self.accepted == self.original:
            return ""
        return "".join(difflib.unified_diff(
            self.original.decode("utf-8").splitlines(keepends=True),
            self.accepted.decode("utf-8").splitlines(keepends=True),
            fromfile=f"a/{self.path.name}",
            tofile=f"b/{self.path.name}",
        ))


# ── Apply mutation to file ───────────────────────────────────────────────────

def apply_mutation(mutation: Mutation, harness_dir: Path) -> bool:
    """Apply a mutation to the harness file. Returns True if successful."""
    try:
        root = harness_dir.resolve()
        target = (root / mutation.target_file).resolve()
        target.relative_to(root)
    except ValueError:
        print(f"[proposer] Refusing target outside harness dir: {mutation.target_file}", file=sys.stderr)
        return False

    if not target.exists() or not target.is_file():
        print(f"[proposer] Target file not found: {target}", file=sys.stderr)
        return False
    if target.stat().st_size > MAX_HARNESS_FILE_BYTES:
        print(f"[proposer] Target file too large: {target}", file=sys.stderr)
        return False

    content = target.read_text(encoding="utf-8")

    if mutation.old_text and mutation.old_text in content:
        new_content = content.replace(mutation.old_text, mutation.new_text, 1)
        target.write_text(new_content, encoding="utf-8")
        print(f"[proposer] Applied mutation: {mutation.description}")
        print(f"[proposer] File: {target}")
        return True
    elif mutation.old_text:
        # Fuzzy match: try to find a close match
        lines = content.splitlines()
        old_lines = mutation.old_text.splitlines()
        if old_lines:
            first_line = old_lines[0].strip()
            for i, line in enumerate(lines):
                if first_line in line:
                    print(f"[proposer] Fuzzy match at line {i+1}", file=sys.stderr)
                    # Apply at this location
                    start = content.find(line)
                    new_content = content[:start] + mutation.new_text + content[start + len(line):]
                    target.write_text(new_content, encoding="utf-8")
                    print(f"[proposer] Applied mutation (fuzzy): {mutation.description}")
                    return True
        print(f"[proposer] Could not find old_text in {target.name}", file=sys.stderr)
        return False
    else:
        # No old_text means append
        content += f"\n\n// [PROPOSER gen={mutation.failure_type}]\n{mutation.new_text}\n"
        target.write_text(content, encoding="utf-8")
        print(f"[proposer] Appended mutation: {mutation.description}")
        return True


# ── GEPA-style evolution ─────────────────────────────────────────────────────

def select_mutation_type(failure_type: str, generation: int) -> MutationType:
    """GEPA selection: pick mutation type based on failure + exploration pressure."""
    candidates = FAILURE_TO_MUTATION.get(failure_type, [MutationType.PROMPT_INJECT])

    # Early generations: exploit (first candidate = most likely fix)
    # Later generations: explore (try less obvious mutations)
    if generation < 2:
        return candidates[0]
    elif generation < 5 and len(candidates) > 1:
        return candidates[1]
    else:
        # Full exploration: cycle through all types
        all_types = list(MutationType)
        return all_types[generation % len(all_types)]


# ── Main proposer pipeline ───────────────────────────────────────────────────

async def propose(
    taxonomy_path: Path,
    harness_dir: Path,
    generation: int = 0,
    use_llm: bool = True,
    apply: bool = False,
    logs_dir: Optional[Path] = None,
    memory_path: Optional[Path] = None,
    model: Optional[str] = None,
    company_id: Optional[str] = None,
) -> Optional[Proposal]:
    """
    Main proposer entry point (trajectory-aware).

    1. Load failure taxonomy
    2. Load harness code
    3. Read this company's improvement memory, flagging what was measured on another model
    4. Build trajectory context from NDJSON traces (Continual Harness)
    5. Generate mutation (LLM or template)
    6. Optionally apply to harness
    7. Return proposal for logging
    """
    # 1. Load taxonomy
    taxonomy = json.loads(taxonomy_path.read_text())
    dominant = taxonomy.get("dominant_failure", "UNKNOWN")

    if dominant == "PASS" or dominant == "UNKNOWN":
        print("[proposer] No failures to address — skipping proposal.")
        return None

    # 2. Load harness
    harness_file = harness_dir / "agent-chat-stream-server.ts"
    harness_code = harness_file.read_text() if harness_file.exists() else ""

    # The proposer may send this text to a model provider.
    entries = []
    if memory_path and company_id:
        entries = [
            entry
            for entry in load_memory(memory_path)
            if entry.attempt.get("provenance", {}).get("company_id") == company_id
        ]
    memory_text = render_memory(entries, model=model)
    if entries:
        print(f"[proposer] Improvement memory: {len(entries)} changes tried so far")

    # 4. Build trajectory context from NDJSON traces
    trajectory_context = ""
    if logs_dir and logs_dir.exists():
        classifications = taxonomy.get("classifications", [])
        trajectory_context = build_trajectory_context(classifications, logs_dir)
        if trajectory_context:
            print(f"[proposer] Loaded trajectory context ({len(trajectory_context)} chars)")

    # 5. Generate mutation
    mutation: Optional[Mutation] = None

    if use_llm:
        from meta_harness import read_harness_excerpt
        excerpt = read_harness_excerpt()
        mutation = await propose_with_llm(taxonomy, excerpt, memory_text, generation, trajectory_context)
        if mutation:
            print(f"[proposer] LLM proposed: {mutation.description}")

    if not mutation:
        # Fallback to template
        mutation = generate_template_mutation(dominant, harness_code, taxonomy)
        if mutation:
            print(f"[proposer] Template proposed: {mutation.description}")

    if not mutation:
        print(f"[proposer] Could not generate mutation for {dominant}", file=sys.stderr)
        return None

    # 5. Apply if requested
    if apply:
        success = apply_mutation(mutation, harness_dir)
        if not success:
            print("[proposer] Mutation application failed — skipping", file=sys.stderr)
            return None

    # 6. Build proposal
    candidate_id = f"gen{generation:02d}_{int(time.time()) % 100000}"
    proposal = Proposal(
        candidate_id=candidate_id,
        mutations=[mutation],
        taxonomy_summary=taxonomy.get("summary", {}),
        expected_improvement=mutation.hypothesis,
        generation=generation,
    )

    return proposal


# ── Integration with meta_harness iteration loop ─────────────────────────────

async def auto_propose_and_apply(
    candidate_dir: Path,
    harness_dir: Path,
    generation: int = 0,
    *,
    memory_path: Path,
    provenance: dict[str, Any],
) -> Optional[Proposal]:
    """
    Called by meta_harness.py between iterations (replaces the manual ENTER prompt).

    Reads failure_taxonomy.json from candidate_dir, proposes a mutation,
    applies it to harness_dir, records it in the improvement memory with its
    prediction before anything evaluates it, and returns the proposal.
    meta_harness.py records the outcome after the next evaluation.

    Trajectory-aware: loads NDJSON traces from candidate_dir/results/ so the
    teacher model can see what the agent actually did (Continual Harness pattern).
    """
    taxonomy_path = candidate_dir / "failure_taxonomy.json"
    if not taxonomy_path.exists():
        print("[proposer] No failure_taxonomy.json found — skipping auto-propose")
        return None

    # NDJSON logs live in candidate_dir/results/*.ndjson
    logs_dir = candidate_dir / "results"

    use_llm = bool(
        (os.environ.get("OPENROUTER_API_KEY") or os.environ.get("HSM_OPENROUTER_API_KEY") or "").strip()
    )

    proposal = await propose(
        taxonomy_path=taxonomy_path,
        harness_dir=harness_dir,
        generation=generation,
        use_llm=use_llm,
        apply=True,
        logs_dir=logs_dir,
        memory_path=memory_path,
        model=provenance.get("model"),
        company_id=provenance.get("company_id"),
    )

    if proposal:
        # Save proposal
        proposal_path = candidate_dir / "proposal.json"
        proposal_path.write_text(json.dumps(proposal.to_dict(), indent=2))
        print(f"[proposer] Proposal saved: {proposal_path}")

        mutation = proposal.mutations[0]
        record_attempt(
            memory_path,
            attempt_id=proposal.candidate_id,
            root_cause=mutation.failure_type,
            change=f"{mutation.mutation_type.value} on {mutation.target_function}: {mutation.description}",
            rationale=mutation.hypothesis,
            predicted_delta=mutation.predicted_delta,
            provenance={**provenance, "generation": generation},
        )

    return proposal


def propose_runtime_mechanism(
    *,
    taxonomy_path: Path,
    research_contract_path: Path,
    candidate_id: str,
    parent_candidate_id: str | None,
    generation: int,
) -> dict[str, Any]:
    """Emit an inert runtime-policy candidate instead of mutating source code."""
    from runtime_policy_research import propose_runtime_policy_delta

    taxonomy = json.loads(taxonomy_path.read_text(encoding="utf-8"))
    contract = json.loads(research_contract_path.read_text(encoding="utf-8"))
    failure_tags = {
        str(taxonomy.get("dominant_failure") or "").strip(),
        *(
            str(row.get("failure_type") or "").strip()
            for row in taxonomy.get("classifications", [])
            if isinstance(row, dict)
        ),
    }
    failure_tags.discard("")
    failure_tags.discard("PASS")
    failure_tags.discard("UNKNOWN")
    return propose_runtime_policy_delta(
        contract=contract,
        candidate_id=candidate_id,
        parent_candidate_id=parent_candidate_id,
        generation=generation,
        failure_tags=failure_tags,
    )


# ── CLI ──────────────────────────────────────────────────────────────────────

async def _cli_main():
    import argparse

    ap = argparse.ArgumentParser(description="GEPA-style automated proposer (trajectory-aware)")
    ap.add_argument("--taxonomy", required=True, help="Path to failure_taxonomy.json")
    ap.add_argument("--harness", default=str(Path(__file__).resolve().parents[2] / "web/company-console/app/lib"),
                    help="Path to harness directory")
    ap.add_argument("--logs-dir", default="", help="Path to NDJSON log directory (for trajectory context)")
    ap.add_argument("--output", default="", help="Path to write proposal JSON")
    ap.add_argument("--generation", type=int, default=0, help="GEPA generation number")
    ap.add_argument("--no-llm", action="store_true", help="Use template-only mode (no LLM)")
    ap.add_argument("--apply", action="store_true", help="Apply mutation directly to harness")
    ap.add_argument("--memory", default="", help="Improvement memory to read (JSONL); this command records nothing in it")
    ap.add_argument("--model", default="", help="provider/model the harness runs on, to flag memory entries measured on another")
    ap.add_argument(
        "--proposal-kind",
        choices=("prompt-mutation", "runtime-policy"),
        default="prompt-mutation",
        help="Emit a source mutation or a governed RuntimePolicyDelta",
    )
    ap.add_argument(
        "--research-contract",
        default="",
        help="Sealed runtime-policy research contract (required for runtime-policy)",
    )
    ap.add_argument("--candidate-id", default="", help="Stable runtime-policy candidate id")
    ap.add_argument("--parent-candidate-id", default="", help="Optional parent candidate id")
    args = ap.parse_args()

    if args.proposal_kind == "runtime-policy":
        if args.apply:
            print(
                "error: runtime-policy proposals cannot be applied by the proposer; "
                "they require separate human review and promotion",
                file=sys.stderr,
            )
            sys.exit(2)
        if not args.research_contract:
            ap.error("--research-contract is required for --proposal-kind runtime-policy")
        if not args.candidate_id.strip():
            ap.error("--candidate-id is required for --proposal-kind runtime-policy")
        try:
            runtime_proposal = propose_runtime_mechanism(
                taxonomy_path=Path(args.taxonomy),
                research_contract_path=Path(args.research_contract),
                candidate_id=args.candidate_id.strip(),
                parent_candidate_id=args.parent_candidate_id.strip() or None,
                generation=args.generation,
            )
        except (OSError, ValueError, json.JSONDecodeError) as error:
            print(f"error: could not build runtime-policy proposal: {error}", file=sys.stderr)
            sys.exit(2)
        output = json.dumps(runtime_proposal, indent=2)
        if args.output:
            Path(args.output).write_text(output + "\n", encoding="utf-8")
            print(f"[proposer] Written to {args.output}")
        else:
            print(output)
        return

    logs_dir = Path(args.logs_dir) if args.logs_dir else None

    proposal = await propose(
        taxonomy_path=Path(args.taxonomy),
        harness_dir=Path(args.harness),
        generation=args.generation,
        use_llm=not args.no_llm,
        apply=args.apply,
        logs_dir=logs_dir,
        memory_path=Path(args.memory) if args.memory else None,
        model=args.model or None,
    )

    if proposal:
        output = json.dumps(proposal.to_dict(), indent=2)
        if args.output:
            Path(args.output).write_text(output)
            print(f"[proposer] Written to {args.output}")
        else:
            print(output)
    else:
        print("[proposer] No proposal generated.", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    import asyncio
    asyncio.run(_cli_main())
