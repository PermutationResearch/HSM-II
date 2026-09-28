"""Build the calibration payload sections offline. Sends nothing.

Harness text is extracted verbatim from the Rust/TS sources at the worktree
HEAD. Tool results are generated from open-source crates in the local cargo
registry, so no company data or private repository content is included.
"""
import json, os, re, subprocess, sys, uuid, glob

W = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
OUT = os.environ.get("HSM_TOKEN_CALIBRATION_OUT", os.path.join(W, "target", "token-calibration"))
os.makedirs(OUT, exist_ok=True)


def rust_literal_at(src: str, start: int) -> str:
    """Parse the Rust string literal beginning at src[start] == '"'."""
    assert src[start] == '"', src[start:start + 40]
    i, out = start + 1, []
    while True:
        c = src[i]
        if c == '"':
            return "".join(out)
        if c == "\\":
            n = src[i + 1]
            if n == "\n":  # line continuation: skip newline + leading whitespace
                i += 2
                while src[i] in " \t":
                    i += 1
                continue
            out.append({"n": "\n", "t": "\t", '"': '"', "\\": "\\", "'": "'", "0": "\0", "r": "\r"}[n])
            i += 2
            continue
        out.append(c)
        i += 1


def fn_literal(path: str, signature_regex: str) -> str:
    src = open(os.path.join(W, path)).read()
    m = re.search(signature_regex, src)
    assert m, signature_regex
    return rust_literal_at(src, src.index('"', m.end()))


def fmt(template: str, **values) -> str:
    """Rust format! with named arguments."""
    out = re.sub(r"\{\{|\}\}|\{([a-z_]+)\}", lambda m: {"{{": "{", "}}": "}"}.get(m.group(0)) or str(values[m.group(1)]), template)
    return out


# ── S1: worker system prompt rules + few-shot (Company OS worker branch) ──
ea = open(os.path.join(W, "src/personal/enhanced_agent.rs")).read()
i = ea.index("let system_prompt = format!(")
system_template = rust_literal_at(ea, ea.index('"', i))
workspace_rule = rust_literal_at(ea, ea.index('"', ea.index("let workspace_tool_rule = if")))
completion_rule = rust_literal_at(ea, ea.index('"', ea.index("let completion_rule = if is_company_os_worker")))
few_shot = rust_literal_at(ea, ea.index('"', ea.index("let few_shot_example = if is_company_os_worker")))

# ── S2: tool list, 24 lines in the harness format, real descriptions ──
def tool_descriptions():
    descs = {}
    for f in glob.glob(os.path.join(W, "src/tools/**/*.rs"), recursive=True):
        s = open(f).read()
        for m in re.finditer(r'fn name\(&self\) -> &str \{\s*"([a-z0-9_]+)"', s):
            name = m.group(1)
            d = s.find("fn description(&self) -> &str", m.end())
            if d == -1 or d - m.end() > 400:
                continue
            q = s.find('"', d)
            if q - d > 80:
                continue
            descs.setdefault(name, rust_literal_at(s, q))
    return descs

descs = tool_descriptions()
# The 24 most-called tools in agent_run_trace_steps (tool_end), then fill.
exposed = ["company_memory_search", "list_directory", "company_update_task", "company_list_tasks",
           "company_create_task", "bash", "read", "company_tool_discover", "finalize_response",
           "grep", "find", "search_files", "web_search", "company_persona_sidecar_status",
           "company_web_search", "company_tool_call", "execute_tools_batch", "browser_navigate",
           "company_bv_next", "company_memory_append", "company_tool_describe", "skills_list",
           "company_task_requires_human", "http_request"]
tool_lines = []
for rank, name in enumerate(exposed):
    d = descs.get(name, f"{name.replace('_', ' ')} tool")
    tool_lines.append(f"- {name}: {d} [score={max(0.5, 9.5 - rank * 0.4):.1f}]")
tools_description = "\n".join(tool_lines)

s1_rules = fmt(system_template, tools_description="", completion_rule=completion_rule,
               workspace_tool_rule=workspace_rule, few_shot_example=few_shot)
s12_full = fmt(system_template, tools_description=tools_description, completion_rule=completion_rule,
               workspace_tool_rule=workspace_rule, few_shot_example=few_shot)

# ── S3: first user message: harness preamble with placeholder ids + synthetic task ──
hw = open(os.path.join(W, "src/company_os/http_worker.rs")).read()
pre = hw.index('"## Your execution identity')
preamble_template = rust_literal_at(hw, pre)
preamble = fmt(
    preamble_template,
    actor="worker-agent", company_id=uuid.UUID(int=1), task_id=uuid.UUID(int=2), run_id=uuid.UUID(int=3),
    premortem=fn_literal("src/company_os/company_ralph.rs", r"pub fn preflight_compact\(\) -> &'static str \{"),
    grounding_gate="",
    operator_contract=fn_literal("src/company_os/http_worker.rs", r"fn company_os_operator_contract_markdown\(\) -> &'static str \{"),
    playbook="", supervisor="",
    policy=fn_literal("src/company_os/http_worker.rs", r"fn company_os_clarification_policy_markdown\(\) -> &'static str \{"),
    retrieved_policy=fn_literal("src/company_os/http_worker.rs", r"fn company_os_retrieved_content_policy_markdown\(\) -> &'static str \{"),
)
synthetic_task = ("## Task\n\nInvestigate why the nightly integration build started failing after the last "
                  "dependency bump, identify the root cause, and leave a note on the task with the fix you "
                  "recommend and the evidence you gathered.")
s3_user = preamble + "\n" + synthetic_task

# ── S4: tool results of the dominant types, from public crate sources ──
reg = sorted(glob.glob(os.path.expanduser("~/.cargo/registry/src/*/serde_json-1.*")))[-1]
def run(cmd, cap):
    return subprocess.run(cmd, shell=True, cwd=reg, capture_output=True, text=True).stdout[:cap]
CAP = 12 * 1024  # the new offload threshold: what now reaches the model at most
results = {
    "list_directory": run("find . -maxdepth 3 | sort", CAP),
    "grep": run("grep -rn 'fn ' src | head -400", CAP),
    "bash": run("git log --oneline -40 2>/dev/null || ls -la src", CAP) or run("ls -la src tests", CAP),
    "read": run("awk '{printf \"%6d\\t%s\\n\", NR, $0}' src/value/mod.rs", CAP),
    "company_memory_search": json.dumps({"results": [
        {"id": str(uuid.UUID(int=100 + k)), "title": f"Runbook note {k}", "kind": "playbook",
         "summary_l1": "Deployment checklist: freeze merges, tag the release, run the smoke suite, "
                       "watch error budgets for thirty minutes, then announce in the release channel.",
         "score": round(0.9 - k * 0.05, 2), "context_key": "engineering"} for k in range(12)]}, indent=None),
}

# ── Console: exact TS policy renders (full and lean) ──
console = subprocess.run(
    ["node", "--input-type=module", "-e",
     'import {renderAudienceModeSection as r} from "./app/lib/agent-chat-prompt-policy.mjs";'
     'console.log(JSON.stringify({full: r("operator_chat", false), lean: r("operator_chat", false, "lean")}))'],
    cwd=os.path.join(W, "web/company-console"), capture_output=True, text=True, check=True).stdout
console = json.loads(console)

sections = {
    "worker_system_rules": s1_rules,
    "worker_system_full": s12_full,
    "worker_tool_list": tools_description,
    "worker_first_user_message": s3_user,
    **{f"tool_result_{k}": v for k, v in results.items()},
    "console_policy_full": console["full"],
    "console_policy_lean": console["lean"],
}
json.dump(sections, open(os.path.join(OUT, "sections.json"), "w"), indent=1)
for k, v in sections.items():
    print(f"{k:34s} {len(v):7d} chars  chars/4={len(v)//4:6d}")
missing = [n for n in exposed if n not in descs]
print("tools without an extracted description (placeholder used):", missing)
print("public crate used for tool results:", reg)
