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

/** JSON observations are transport data; their owner supplies a narrower type. */
export type CompanyOsActionValue =
  | string | number | boolean | null
  | CompanyOsActionValue[]
  | { [key: string]: CompanyOsActionValue };

export type CompanyOsWorkspaceReady = {
  runtime_ready: boolean;
  workspace_url: string;
};

export type CompanyOsCommandReceipt = {
  execution_id: string;
  status: "succeeded" | "replayed";
};
export type CompanyOsCommandDispatchResponse = {
  schema: "hsm.company_os.command_dispatch.v1";
  executionId: string;
  status: "succeeded" | "replayed";
  receipt: CompanyOsCommandReceipt;
};

/** Parse the host-owned command receipt contract before trusting completion. */
function isCommandDispatchResponse<TResponse>(value: TResponse): value is TResponse & CompanyOsCommandDispatchResponse {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  if (!("schema" in value) || value.schema !== "hsm.company_os.command_dispatch.v1"
      || !("executionId" in value) || typeof value.executionId !== "string"
      || !("status" in value) || (value.status !== "succeeded" && value.status !== "replayed")
      || !("receipt" in value)) return false;
  const receipt = value.receipt;
  if (receipt === null || typeof receipt !== "object" || Array.isArray(receipt)) return false;
  return "execution_id" in receipt && receipt.execution_id === value.executionId
    && "status" in receipt && receipt.status === value.status;
}

export type CompanyOsActionAdapters<TObservation = CompanyOsActionValue, TCommandResponse = CompanyOsActionValue> = {
  refreshCockpit: () => Promise<TObservation>;
  /** Only a trusted local operator host supplies this capability. */
  startWorkspace?: () => Promise<CompanyOsWorkspaceReady>;
  dispatchCommand: (input: RegisteredCommandInput) => Promise<TCommandResponse>;
};
export type CompanyOsActionCompletion<TData = CompanyOsActionValue> = {
  schema: "hsm.company_os.action_completion.v1";
  operationId: string;
  action: CompanyOsActionId;
  status: "succeeded" | "failed";
  evidence: "snapshot_observed" | "runtime_ready" | "command_receipted" | "failure";
  /** An action completion never implies a successful model reply. */
  chatReplyVerified: false;
  data?: TData;
  error?: string;
};
export type CompanyOsActionHandle<TData = CompanyOsActionValue> = {
  operationId: string;
  action: CompanyOsActionId;
  /** Process-local awaitable handle; durable commands keep their host receipt IDs. */
  completion: Promise<CompanyOsActionCompletion<TData>>;
};

export function invokeCompanyOsAction<TObservation, TCommandResponse>(
  input: CompanyOsActionInput,
  adapters: CompanyOsActionAdapters<TObservation, TCommandResponse>,
): CompanyOsActionHandle<TObservation | TCommandResponse | CompanyOsWorkspaceReady> {
  const operationId = globalThis.crypto.randomUUID();
  const base = { schema: "hsm.company_os.action_completion.v1" as const, operationId, action: input.action, chatReplyVerified: false as const };
  const completion = Promise.resolve().then(async (): Promise<CompanyOsActionCompletion<TObservation | TCommandResponse | CompanyOsWorkspaceReady>> => {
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
          if (!isCommandDispatchResponse(data)) {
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
export type RegisteredCommandRequest = {
  operation: string;
  args: string[];
  surface: "cli" | "mcp" | "console";
  idempotency_key?: string;
  approval_id?: string;
  task_id?: string;
  run_id?: string;
};

export function registeredCommandRequest(input: RegisteredCommandInput, surface: RegisteredCommandRequest["surface"]): RegisteredCommandRequest {
  const operation = input.operation.trim();
  if (!operation) throw new Error("operation is required for command dispatch");
  const idempotencyKey = input.idempotency_key?.trim();
  const request: RegisteredCommandRequest = { operation, args: input.args ?? [], surface };
  if (idempotencyKey) request.idempotency_key = idempotencyKey;
  if (input.approval_id) request.approval_id = input.approval_id;
  if (input.task_id) request.task_id = input.task_id;
  if (input.run_id) request.run_id = input.run_id;
  return request;
}
