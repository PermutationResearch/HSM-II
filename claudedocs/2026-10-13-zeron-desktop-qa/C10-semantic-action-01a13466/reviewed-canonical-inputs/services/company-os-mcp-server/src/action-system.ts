/** Shared semantic actions. Adapters supply transport, never authority. */
export const COMPANY_OS_ACTIONS = [
  { id: "cockpit.refresh", title: "Refresh cockpit", effect: "read", completion: "snapshot_observed", localOnly: false },
  { id: "workspace.start", title: "Start workspace", effect: "local_lifecycle", completion: "runtime_ready", localOnly: true },
  { id: "command.dispatch", title: "Dispatch registered command", effect: "governed", completion: "command_receipted", localOnly: false },
] as const;

export type CompanyOsActionId = (typeof COMPANY_OS_ACTIONS)[number]["id"];
export type RegisteredCommandInput = {
  operation: string;
  args?: string[];
  company_id?: string;
  idempotency_key?: string;
  approval_id?: string;
  task_id?: string;
  run_id?: string;
  confirm?: boolean;
};
export type CompanyOsActionInput =
  | { action: "cockpit.refresh" }
  | { action: "workspace.start" }
  | { action: "command.dispatch"; command: RegisteredCommandInput };

export type CompanyOsActionAdapters = {
  refreshCockpit: () => Promise<unknown>;
  /** Only a trusted local operator host supplies this capability. */
  startWorkspace?: () => Promise<{ runtime_ready: boolean; workspace_url: string }>;
  dispatchCommand: (input: RegisteredCommandInput) => Promise<unknown>;
};
export type CompanyOsActionCompletion = {
  schema: "hsm.company_os.action_completion.v1";
  operationId: string;
  action: CompanyOsActionId;
  status: "succeeded" | "failed";
  evidence: "snapshot_observed" | "runtime_ready" | "command_receipted" | "failure";
  /** An action completion never implies a successful model reply. */
  chatReplyVerified: false;
  data?: unknown;
  error?: string;
};
export type CompanyOsActionHandle = {
  operationId: string;
  action: CompanyOsActionId;
  /** Process-local awaitable handle; durable commands keep their host receipt IDs. */
  completion: Promise<CompanyOsActionCompletion>;
};

function record(value: unknown): Record<string, unknown> | undefined {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : undefined;
}

export function invokeCompanyOsAction(
  input: CompanyOsActionInput,
  adapters: CompanyOsActionAdapters,
): CompanyOsActionHandle {
  const operationId = globalThis.crypto.randomUUID();
  const base = { schema: "hsm.company_os.action_completion.v1" as const, operationId, action: input.action, chatReplyVerified: false as const };
  const completion = Promise.resolve().then(async (): Promise<CompanyOsActionCompletion> => {
    try {
      switch (input.action) {
        case "cockpit.refresh":
          return { ...base, status: "succeeded", evidence: "snapshot_observed", data: await adapters.refreshCockpit() };
        case "workspace.start": {
          if (!adapters.startWorkspace) throw new Error("workspace.start requires a trusted local operator host");
          const data = await adapters.startWorkspace();
          if (data.runtime_ready !== true || !data.workspace_url) throw new Error("launcher completion did not verify workspace runtime readiness");
          return { ...base, status: "succeeded", evidence: "runtime_ready", data };
        }
        case "command.dispatch": {
          const data = await adapters.dispatchCommand(input.command);
          const response = record(data);
          const receipt = record(response?.receipt);
          if (response?.schema !== "hsm.company_os.command_dispatch.v1" || typeof response.executionId !== "string" ||
              receipt?.execution_id !== response.executionId || receipt.status !== response.status ||
              !["succeeded", "replayed"].includes(String(response.status))) {
            return { ...base, status: "failed", evidence: "failure", data, error: "command did not return a successful terminal host receipt" };
          }
          return { ...base, status: "succeeded", evidence: "command_receipted", data };
        }
        default:
          throw new Error("unknown Company OS action");
      }
    } catch (error) {
      return { ...base, status: "failed", evidence: "failure", error: error instanceof Error ? error.message : String(error) };
    }
  });
  return { operationId, action: input.action, completion };
}

/** All remote surfaces retain the same authoritative dispatch request. */
export function registeredCommandRequest(input: RegisteredCommandInput, surface: "cli" | "mcp" | "console") {
  const operation = input.operation.trim();
  if (!operation) throw new Error("operation is required for command dispatch");
  const idempotencyKey = input.idempotency_key?.trim();
  return {
    operation,
    args: input.args ?? [],
    surface,
    ...(idempotencyKey ? { idempotency_key: idempotencyKey } : {}),
    ...(input.approval_id ? { approval_id: input.approval_id } : {}),
    ...(input.task_id ? { task_id: input.task_id } : {}),
    ...(input.run_id ? { run_id: input.run_id } : {}),
  };
}
