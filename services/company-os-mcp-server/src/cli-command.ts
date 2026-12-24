import type { CompanyOsHost } from "./integration.js";
import type { McpCliCommand } from "./mcp-cli.js";
import type { SetupAgentId } from "./setup.js";

export type OperatorUtility = "doctor" | "status" | "usage" | "cost" | "mcp" | "context" | "stats";

export type CompletionShell = "zsh" | "bash" | "fish";

/** Server resources whose ids `company-os __complete` can list for shell completion. */
export type CompletionResource = "company" | "task" | "run" | "approval" | "receipt";

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

/**
 * Every operator CLI invocation parses into exactly one of these. The command
 * spec (`cli-spec.ts`) produces them; `executeCli` runs them.
 */
export type CompanyOsCliCommand =
  | { kind: "help"; topic?: string[] }
  | { kind: "schema"; topic?: string[] }
  | { kind: "mcp"; command: McpCliCommand }
  | { kind: "action"; args: string[] }
  | { kind: "launcher"; args: string[] }
  | { kind: "chat"; threadId?: string }
  | {
      kind: "login";
      consoleUrl?: string;
      company?: string;
      force: boolean;
      device: boolean;
      openBrowser: boolean;
    }
  | { kind: "auth_status" }
  | { kind: "logout" }
  | { kind: "company_list" }
  | { kind: "company_use"; company: string }
  | { kind: "document_profile_show"; companyId?: string; section: "profile" | "invoice_format" }
  | {
      kind: "document_profile_set";
      companyId?: string;
      section: "profile" | "invoice_format";
      file: string;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "connect";
      host: CompanyOsHost;
      projectDir?: string;
      apiBase?: string;
      installDir?: string;
      installer?: string;
      start: boolean;
      openBrowser: boolean;
    }
  | { kind: "connect_omp"; agentDir?: string }
  | {
      kind: "setup";
      agents?: string;
      apiBase?: string;
      authHome?: string;
      yes: boolean;
      dryRun: boolean;
    }
  | {
      kind: "agent_setup";
      client: SetupAgentId;
      apiBase?: string;
      yes: boolean;
      dryRun: boolean;
      status: boolean;
      skill: boolean;
    }
  | { kind: "agent_skill" }
  | { kind: "completions"; shell: CompletionShell }
  | { kind: "complete"; words: string[] }
  | { kind: "vocabulary" }
  | { kind: "utilities" }
  | {
      kind: "utility";
      utility: OperatorUtility;
      companyId?: string;
      runId?: string;
      limit?: number;
    }
  | { kind: "today"; companyId?: string; limit?: number }
  | {
      kind: "api";
      method: HttpMethod;
      path: string;
      query: Record<string, string>;
      fields: Record<string, string>;
      input?: string;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | {
      kind: "memory_search";
      companyId?: string;
      query?: string;
      scope?: string;
      latestOnly: boolean;
      artifactType?: string;
    }
  | {
      kind: "task_list";
      companyId?: string;
      state?: string;
      agent?: string;
      limit?: number;
      offset?: number;
    }
  | { kind: "task_show"; companyId?: string; taskId: string }
  | {
      kind: "task_assign";
      companyId?: string;
      taskId: string;
      agent: string;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "task_create";
      companyId?: string;
      title: string;
      specification?: string;
      ownerPersona?: string;
      priority?: number;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | { kind: "task_events"; companyId?: string; taskId: string; afterSeq?: number; limit?: number }
  | {
      kind: "task_run";
      companyId?: string;
      taskId: string;
      prompt?: string;
      skillSlug?: string;
      riskLevel?: string;
      backend?: string;
      workerLane?: string;
      resumeIfStale: boolean;
      watch: boolean;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey: string;
    }
  | {
      kind: "task_cancel";
      companyId?: string;
      taskId: string;
      reason?: string;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "run_events";
      companyId?: string;
      runId: string;
      afterSeq?: number;
      throughSeq?: number;
      limit?: number;
      follow: boolean;
      pollMs?: number;
    }
  | {
      kind: "run_pause";
      companyId?: string;
      runId: string;
      reason?: string;
      holdMs?: number;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | {
      kind: "run_resume";
      companyId?: string;
      runId: string;
      reason?: string;
      confirm: boolean;
      dryRun?: true;
      idempotencyKey?: string;
    }
  | {
      kind: "approval_list";
      companyId?: string;
      status?: string;
      limit?: number;
      offset?: number;
    }
  | {
      kind: "approval_decide";
      companyId?: string;
      approvalId: string;
      decision: "approved" | "rejected";
      reason?: string;
      confirm: boolean;
      dryRun?: true;
    }
  | { kind: "approval_show"; companyId?: string; approvalId: string }
  | { kind: "receipt_list"; companyId?: string; limit?: number }
  | { kind: "receipt_show"; companyId?: string; receiptId: string }
  | { kind: "receipt_verify"; companyId?: string; receiptId: string }
  | { kind: "verify_task"; companyId?: string; taskId: string }
  | { kind: "verify_run"; companyId?: string; runId: string }
  | {
      kind: "ps";
      companyId?: string;
      taskId?: string;
      status?: string;
      limit?: number;
      offset?: number;
    }
  | { kind: "run_story"; view: "inspect" | "what" | "why"; companyId?: string; runId: string }
  | { kind: "timeline"; companyId?: string; runId: string }
  | {
      kind: "diff";
      companyId?: string;
      runId: string;
      fromFrameId: string;
      toFrameId: string;
    }
  | {
      kind: "preview";
      companyId?: string;
      runId: string;
      frameId: string;
      operation: "rewind" | "fork" | "replay";
    }
  | {
      kind: "frame_operation";
      companyId?: string;
      runId: string;
      frameId: string;
      operation: "rewind" | "replay";
    }
  | {
      kind: "steer";
      companyId?: string;
      runId: string;
      text: string;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "prepare_fork";
      companyId?: string;
      runId: string;
      frameId: string;
      sourceCheckpointId: string;
      branches: Array<{ label: string; workspace_slug: string; budget_scope: string }>;
      confirm: boolean;
      dryRun?: true;
    }
  | {
      kind: "select_winner";
      companyId?: string;
      forkId: string;
      winnerBranchId: string;
      rationale: string;
      confirm: boolean;
      dryRun?: true;
    };
