# Strands-Style Company OS Developer Kit

Company OS should feel as easy to build with as modern public agent SDKs, while keeping Company OS semantics: tasks, Beads, memory, policy, approvals, reputation, receipts, and evidence.

This slice adds the public SDK-facing layer in `company-os-sdk/`:

| Strands-style idea | Company OS adaptation |
|---|---|
| Polished `Agent(...)` API | `Agent` wraps Company OS AgentChat and persists optional session events. |
| Typed lifecycle hooks | `CompanyOSHookBus` exposes the Company OS hook order and lets hooks observe, block, retry, rewrite params, require approval, and attach receipts. |
| A2A support | `A2AAgentCard` exposes Company OS agents as remote agents; remote cards become governed tool manifests and external adapter manifests. |
| Graph / swarm / workflow primitives | `CompanyOSGraphBuilder` compiles nodes and edges into Company OS tasks with graph capability refs, dependency metadata, and Beads transition hooks. |
| Session managers | `CompanyOSSessionManager` supports memory sessions; Python also ships `FileSessionStore`; hosted/S3 stores can implement the same contract. |
| Bidi realtime voice agent | `RealtimeVoiceAgent` declares FluidVoice/provider realtime capabilities, interruptions, tool calls, and approval pauses. |
| Eval experiment generation | `EvalExperimentGenerator` creates output, trajectory, helpfulness, faithfulness, goal, tool-selection, and parameter-accuracy eval cases from prompts or company signals. |
| Public tool package/catalog | `companyOSToolCatalog` / `company_os_tool_catalog` and skill catalogs publish installable manifests with permissions, capability cards, reputation, install count, health check, and Attach to agent metadata. |

The Developer Kit intentionally does not bypass Company OS runtime gates. SDK calls should route through existing AgentChat, task ledger, external-adapter, policy, sandbox, reputation, eval, and receipt paths.

## Company OS Hook Order

The core hook order is:

1. `before_invocation`
2. `before_model_call`
3. `after_model_call`
4. `before_tool_call`
5. `after_tool_call`
6. `before_agent_route`
7. `after_agent_route`
8. `before_bead_transition`
9. `after_bead_transition`

Hook decisions support `block`, `retry`, `rewriteParams`, `approvalRequired`, and `receipts`. In Company OS terms, that means an SDK hook can stop risky work, request a bounded retry, rewrite tool/task parameters, force the human approval lane, or attach proof receipts to the run.

## TypeScript

```ts
import { Agent, CompanyOSClient, CompanyOSHookBus } from "@hsm-ii/company-os-sdk";

const client = CompanyOSClient.fromEnv();
const hooks = new CompanyOSHookBus().on("before_tool_call", (event) => {
  console.log(event.payload.tool_name);
});

const agent = new Agent({
  client,
  companyId: "company_uuid",
  agentRef: "operator",
  tools: ["company_memory_search", "company_create_task"],
  hooks,
});

await agent.run("Create a launch-readiness task with evidence.");
```

## Python

```python
from company_os_sdk import Agent, CompanyOSClient, CompanyOSHookBus

client = CompanyOSClient.from_env()
hooks = CompanyOSHookBus()
hooks.on("before_tool_call", lambda event: print(event["payload"].get("tool_name")) or None)

agent = Agent(
    client=client,
    company_id="company_uuid",
    agent_ref="operator",
    tools=["company_memory_search", "company_create_task"],
    hooks=hooks,
)

agent.run("Create a launch-readiness task with evidence.")
```

## Next Wiring Slices

- Add hosted `/sdk/manifest` route that returns package version, supported hooks, tool catalog, and A2A compatibility.
- Add external-adapter A2A consumer route so remote A2A cards can be installed into Company OS from the UI.
- Add SDK graph preview in Workspace so a `CompanyOSGraphBuilder` JSON can be visualized before task creation.
- Add realtime provider transports behind the `RealtimeVoiceAgent` contract.
- Add eval-pack import for `EvalExperimentGenerator` output.
