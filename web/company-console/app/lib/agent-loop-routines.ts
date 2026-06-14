export type AgentLoopRoutineTemplate = {
  id: string;
  title: string;
  loopStep: "idea_to_prd" | "prd_to_execution" | "execution_to_self_verification" | "repeat";
  trigger: "schedule";
  action: "create_task" | "run_worker";
  schedule: string;
  coalesceKey: string;
  promptTemplate: string;
  outputContract: string;
};

export type CompanyWorkflowStep = {
  id: string;
  agent: "prd_writer" | "execution_planner" | "self_verifier" | "loop_memory_writer" | "tool_result_summarizer";
  prompt: string;
  outputSchema: string;
  maxRepairs: number;
};

export type CompanyWorkflowPhase = {
  id: string;
  title: string;
  mode: "pipeline" | "parallel";
  steps: CompanyWorkflowStep[];
};

export type CompanyWorkflowPlan = {
  schema: "company_os.company_workflow_plan.v1";
  routineId: string;
  title: string;
  schedule: string;
  coalesceKey: string;
  budget: {
    maxPhases: number;
    maxSubagents: number;
    maxRepairsPerStep: number;
  };
  phases: CompanyWorkflowPhase[];
  persistence: {
    eventType: "company_workflow_plan";
    runEventGrammar: "company_os.company_workflow_plan.v1";
    verifiedRunProjection: true;
  };
};

export type CompanyWorkflowRunEvent = {
  event_type: "company_workflow_plan";
  phase: "planned";
  payload: {
    grammar: "company_os.company_workflow_plan.v1";
    workflow_plan: CompanyWorkflowPlan;
  };
};

export const agentLoopRoutineTemplates: AgentLoopRoutineTemplate[] = [
  {
    id: "agent-loop-idea-to-prd",
    title: "Idea -> PRD",
    loopStep: "idea_to_prd",
    trigger: "schedule",
    action: "create_task",
    schedule: "business_daily_09_00",
    coalesceKey: "agent-loop-idea-to-prd",
    promptTemplate:
      "Convert the highest-signal business idea, customer signal, or operator note into a concise PRD with problem, user, constraints, success metric, rollout, and risks.",
    outputContract: "prd_v1",
  },
  {
    id: "agent-loop-prd-to-execution",
    title: "PRD -> Execution",
    loopStep: "prd_to_execution",
    trigger: "schedule",
    action: "run_worker",
    schedule: "business_daily_10_00",
    coalesceKey: "agent-loop-prd-to-execution",
    promptTemplate:
      "Turn the approved PRD into an execution plan with scoped tasks, owners, dependencies, acceptance tests, evidence requirements, and approval gates.",
    outputContract: "execution_plan_v1",
  },
  {
    id: "agent-loop-execution-to-self-verification",
    title: "Execution -> AI Self Verification",
    loopStep: "execution_to_self_verification",
    trigger: "schedule",
    action: "run_worker",
    schedule: "business_hourly",
    coalesceKey: "agent-loop-execution-to-self-verification",
    promptTemplate:
      "Inspect the latest execution run, verify outputs against the PRD and acceptance tests, attach evidence, diagnose harness/tool failures, and mark pass, fail, or needs human review.",
    outputContract: "self_verification_report_v1",
  },
  {
    id: "agent-loop-repeat",
    title: "Repeat",
    loopStep: "repeat",
    trigger: "schedule",
    action: "create_task",
    schedule: "business_daily_16_00",
    coalesceKey: "agent-loop-repeat",
    promptTemplate:
      "Close the loop: convert verification findings into the next idea, PRD delta, execution follow-up, durable memory, or playbook update.",
    outputContract: "loop_delta_v1",
  },
];

export function findAgentLoopRoutineTemplate(id: string): AgentLoopRoutineTemplate | undefined {
  return agentLoopRoutineTemplates.find((template) => template.id === id);
}

function stepsForTemplate(template: AgentLoopRoutineTemplate): CompanyWorkflowStep[] {
  if (template.loopStep === "idea_to_prd") {
    return [
      {
        id: "extract_signal",
        agent: "tool_result_summarizer",
        prompt: "Summarize candidate ideas, customer signals, notes, and prior verification deltas into ranked product signals.",
        outputSchema: "idea_signal_summary_v1",
        maxRepairs: 1,
      },
      {
        id: "draft_prd",
        agent: "prd_writer",
        prompt: template.promptTemplate,
        outputSchema: template.outputContract,
        maxRepairs: 1,
      },
    ];
  }
  if (template.loopStep === "prd_to_execution") {
    return [
      {
        id: "decompose_prd",
        agent: "execution_planner",
        prompt: template.promptTemplate,
        outputSchema: template.outputContract,
        maxRepairs: 1,
      },
      {
        id: "summarize_execution_inputs",
        agent: "tool_result_summarizer",
        prompt: "Summarize files, dependencies, approvals, and evidence requirements needed before execution starts.",
        outputSchema: "execution_input_summary_v1",
        maxRepairs: 1,
      },
    ];
  }
  if (template.loopStep === "execution_to_self_verification") {
    return [
      {
        id: "verify_execution",
        agent: "self_verifier",
        prompt: template.promptTemplate,
        outputSchema: template.outputContract,
        maxRepairs: 1,
      },
      {
        id: "summarize_evidence",
        agent: "tool_result_summarizer",
        prompt: "Summarize verification evidence, failed checks, touched files, and operator-visible proof.",
        outputSchema: "verification_evidence_summary_v1",
        maxRepairs: 1,
      },
    ];
  }
  return [
    {
      id: "write_loop_memory",
      agent: "loop_memory_writer",
      prompt: template.promptTemplate,
      outputSchema: template.outputContract,
      maxRepairs: 0,
    },
    {
      id: "next_loop_signal",
      agent: "prd_writer",
      prompt: "Turn the latest loop delta into the next small product opportunity or PRD delta.",
      outputSchema: "next_loop_signal_v1",
      maxRepairs: 1,
    },
  ];
}

export function compileAgentLoopWorkflow(template: AgentLoopRoutineTemplate): CompanyWorkflowPlan {
  const steps = stepsForTemplate(template);
  return {
    schema: "company_os.company_workflow_plan.v1",
    routineId: template.id,
    title: template.title,
    schedule: template.schedule,
    coalesceKey: template.coalesceKey,
    budget: {
      maxPhases: 2,
      maxSubagents: steps.length,
      maxRepairsPerStep: 1,
    },
    phases: [
      {
        id: template.loopStep,
        title: template.title,
        mode: template.loopStep === "prd_to_execution" || template.loopStep === "execution_to_self_verification" ? "parallel" : "pipeline",
        steps,
      },
    ],
    persistence: {
      eventType: "company_workflow_plan",
      runEventGrammar: "company_os.company_workflow_plan.v1",
      verifiedRunProjection: true,
    },
  };
}

export function compileAgentLoopWorkflowRunEvent(template: AgentLoopRoutineTemplate): CompanyWorkflowRunEvent {
  return {
    event_type: "company_workflow_plan",
    phase: "planned",
    payload: {
      grammar: "company_os.company_workflow_plan.v1",
      workflow_plan: compileAgentLoopWorkflow(template),
    },
  };
}

export const agentLoopWorkflowPlans: CompanyWorkflowPlan[] = agentLoopRoutineTemplates.map(compileAgentLoopWorkflow);
