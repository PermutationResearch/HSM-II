import { z } from "zod";

export const DESKTOP_OBSERVE_SCHEMA = "hsm.company_os.desktop_observe.v1";
export const DESKTOP_COMPUTER_SCHEMA = "hsm.company_os.desktop_computer.v1";
export const DESKTOP_READINESS_SCHEMA = "hsm.company_os.desktop_control_readiness.v1";

function printable(value: string): boolean {
  return value.trim().length > 0
    && ![...value].some((character) => /\p{Cc}/u.test(character));
}

const PrintableKey = z.string().min(1).max(256).regex(
  /^[A-Za-z0-9._:@/-]+$/,
  "must be a setup-readiness-safe identifier",
);
const NodeRef = z.string().min(1).max(256).refine(printable, "must contain non-control characters");
const InputKey = z.string().min(1).max(100).refine(printable, "must contain non-control characters");
const I32 = z.number().int().min(-2_147_483_648).max(2_147_483_647);

type JsonValue = string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };
const JsonValueSchema: z.ZodType<JsonValue> = z.lazy(() => z.union([
  z.string(),
  z.number().finite(),
  z.boolean(),
  z.null(),
  z.array(JsonValueSchema),
  z.record(JsonValueSchema),
]));

function containsAmbientExecutionField(value: JsonValue): boolean {
  if (Array.isArray(value)) return value.some(containsAmbientExecutionField);
  if (value === null || typeof value !== "object") return false;
  return Object.entries(value).some(([key, nested]) => (
    ["shell", "command", "script", "executable"].includes(key.toLowerCase())
    || containsAmbientExecutionField(nested)
  ));
}

const Postcondition = JsonValueSchema.superRefine((value, context) => {
  if (new TextEncoder().encode(JSON.stringify(value)).byteLength > 8192) {
    context.addIssue({ code: z.ZodIssueCode.custom, message: "postcondition exceeds 8192 bytes" });
  }
  if (containsAmbientExecutionField(value)) {
    context.addIssue({ code: z.ZodIssueCode.custom, message: "postcondition contains an ambient execution field" });
  }
});

export const ObserveInputSchema = z.object({
  idempotency_key: PrintableKey,
  target_bundle_id: z.string().min(3).max(255).regex(/^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/).optional(),
}).strict();

const DesktopOperation = z.enum([
  "click",
  "double_click",
  "move",
  "scroll",
  "focus_node",
  "set_value",
  "type_text",
  "key",
]);

export const ComputerAdvertisedInputSchema = z.object({
  idempotency_key: PrintableKey,
  action_id: z.string().uuid().optional(),
  operation: DesktopOperation,
  frame_id: z.string().uuid().optional(),
  snapshot_id: z.string().uuid().optional(),
  node_ref: NodeRef.optional(),
  x: I32.optional(),
  y: I32.optional(),
  delta_x: I32.optional(),
  delta_y: I32.optional(),
  text: z.string().max(16_000).optional(),
  key: InputKey.optional(),
  postcondition: Postcondition.optional(),
}).strict();

export const ComputerInputSchema = ComputerAdvertisedInputSchema.superRefine((value, context) => {
  const coordinate = ["click", "double_click", "move", "scroll"].includes(value.operation);
  const semantic = ["focus_node", "set_value"].includes(value.operation);
  const textOrKey = ["type_text", "key"].includes(value.operation);

  if (coordinate) {
    if (!value.frame_id) {
      context.addIssue({ code: z.ZodIssueCode.custom, path: ["frame_id"], message: "coordinate actions require frame_id" });
    }
    if (value.x === undefined) {
      context.addIssue({ code: z.ZodIssueCode.custom, path: ["x"], message: "coordinate actions require x" });
    }
    if (value.y === undefined) {
      context.addIssue({ code: z.ZodIssueCode.custom, path: ["y"], message: "coordinate actions require y" });
    }
  }
  if (semantic) {
    if (!value.snapshot_id) {
      context.addIssue({ code: z.ZodIssueCode.custom, path: ["snapshot_id"], message: "semantic actions require snapshot_id" });
    }
    if (!value.node_ref) {
      context.addIssue({ code: z.ZodIssueCode.custom, path: ["node_ref"], message: "semantic actions require node_ref" });
    }
  }
  if (textOrKey && !value.frame_id && !value.snapshot_id) {
    context.addIssue({ code: z.ZodIssueCode.custom, path: ["frame_id"], message: "input actions require frame_id or snapshot_id" });
  }
  if (value.operation === "type_text" && value.text === undefined) {
    context.addIssue({ code: z.ZodIssueCode.custom, path: ["text"], message: "type_text requires text" });
  }
  if (value.operation === "key" && value.key === undefined) {
    context.addIssue({ code: z.ZodIssueCode.custom, path: ["key"], message: "key requires key" });
  }
});

export type ObserveInput = z.infer<typeof ObserveInputSchema>;
export type ComputerInput = z.infer<typeof ComputerInputSchema>;

export const DESKTOP_TOOL_NAMES = [
  "company_os_desktop_observe",
  "company_os_desktop_computer",
] as const;
