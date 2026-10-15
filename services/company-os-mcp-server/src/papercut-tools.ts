import { z } from "zod";
import { CompanyOsMcpClient, requireConfirmation } from "./client.js";

type RegisterTool = <I extends z.ZodRawShape>(
  name: string, description: string, schema: I,
  handler: (input: z.infer<z.ZodObject<I>>) => Promise<unknown> | unknown,
) => void;

/** Shared Company OS/Zeron agent access to the existing canonical ledger. */
export function registerCompanyOsPapercutTools(tool: RegisterTool, client: CompanyOsMcpClient) {
  const company_id = z.string().uuid().optional().describe("Company UUID; defaults to the authenticated company.");
  const papercut_id = z.string().uuid();
  const category = z.enum(["dead-end", "broken-tool", "flaky-command", "friction", "other"]).optional();
  const severity = z.enum(["info", "low", "medium", "high", "critical"]).optional();
  const pagination = { limit: z.number().int().min(1).max(500).optional(), offset: z.number().int().min(0).optional() };
  const approval = {
    confirm: z.boolean().optional().describe("Explicit operator confirmation in strict mode."),
    approval_id: z.string().min(1).max(200).optional().describe("Human-decided workflow approval required in bound mode."),
  };
  const root = (companyId?: string) => `/api/company/companies/${encodeURIComponent(client.requireCompanyId(companyId))}/papercuts`;
  const item = (companyId: string | undefined, id: string) => `${root(companyId)}/${encodeURIComponent(id)}`;

  tool("company_os_list_papercuts", "Inspect the company Papercut inbox, recurrence counts, severity, and source links. Returns the canonical ledger with optional filters and bounded pagination; read-only.",
    { company_id, status: z.enum(["open", "promoted", "resolved"]).optional(), category, severity, recurring: z.boolean().optional(), ...pagination },
    ({ company_id, ...query }) => client.get(root(company_id), { query }));

  tool("company_os_list_papercut_occurrences", "Read the append-only evidence history for one company Papercut, including run, task, step, and tool-call links. Page by limit/offset and use the returned total to detect omitted history; read-only.",
    { company_id, papercut_id, ...pagination },
    ({ company_id, papercut_id, ...query }) => client.get(`${item(company_id, papercut_id)}/occurrences`, { query }));

  tool("company_os_papercut", "Record a dead-end, broken tool, flaky command, or recurring friction immediately in the authenticated company Papercut ledger. Retains evidence and deduplicates recurring observations. Include safe context or a workaround and optional source links. Never include credentials or secrets. This records operational evidence; it does not promote memory or fix the underlying issue.",
    { company_id, summary: z.string().trim().min(1).max(500), context: z.string().max(2000).optional(), category, severity,
      run_id: z.string().uuid().optional(), task_id: z.string().uuid().optional(),
      step_index: z.number().int().min(0).max(2147483647).optional(), step_external_id: z.string().max(256).optional(),
      tool_call_id: z.string().max(256).optional(), tool_name: z.string().max(256).optional(), ...approval },
    (input) => {
      const { company_id, confirm, approval_id, ...body } = input;
      const path = root(company_id);
      if ((body.step_index !== undefined || body.step_external_id) && !body.run_id) throw new Error("papercut step link requires run_id");
      requireConfirmation(client, "recording Company OS Papercut evidence", { company_id, confirm, approval_id });
      return client.post(path, body);
    });

  tool("company_os_resolve_papercut", "Resolve a company Papercut after verifying the underlying fix. Retains all occurrence evidence and accepts a secret-free resolution note; respects Company OS mutation approval.",
    { company_id, papercut_id, note: z.string().max(2000).optional(), ...approval },
    ({ company_id, papercut_id, confirm, approval_id, ...body }) => {
      const path = `${item(company_id, papercut_id)}/resolve`;
      requireConfirmation(client, "resolving a Company OS Papercut", { company_id, confirm, approval_id });
      return client.post(path, body);
    });

  tool("company_os_promote_papercut", "Promote recurring company Papercut evidence into one governed remediation task. The server retains source evidence and returns the existing task on repeated promotion. Optional title, specification, owner, and priority customize the task; approval is required by the active mutation policy.",
    { company_id, papercut_id, title: z.string().trim().min(1).max(500).optional(), specification: z.string().max(12000).optional(),
      owner_persona: z.string().max(256).optional(), priority: z.number().int().min(0).max(100).optional(), ...approval },
    ({ company_id, papercut_id, confirm, approval_id, ...body }) => {
      const path = `${item(company_id, papercut_id)}/promote-task`;
      requireConfirmation(client, "promoting a Company OS Papercut into a task", { company_id, confirm, approval_id });
      return client.post(path, body);
    });
}
