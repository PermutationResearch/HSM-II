import { z } from "zod";

import { COMPANY_OS_RESULT_SCHEMA } from "./mcp-presentation.js";

// Executable projection of schemas/company_os_result.v1.json. The checked-in
// JSON Schema remains authoritative; the all-tools parity test rejects drift.
const evidenceRef = z
  .object({
    kind: z.string().min(1).max(96),
    id: z.string().min(1).max(256),
    event_seq: z.number().int().min(0).optional(),
    digest: z.string().max(256).optional(),
  })
  .strict();

export const COMPANY_OS_RESULT_OUTPUT_SHAPE = {
  schema: z.literal(COMPANY_OS_RESULT_SCHEMA),
  kind: z.string().min(1).max(96),
  outcome: z
    .object({
      state: z.enum(["succeeded", "partial", "approval_required", "refused", "failed"]),
      code: z.string().min(1).max(160).optional(),
      message: z.string().max(480).optional(),
    })
    .strict(),
  subject: z
    .object({
      company_id: z.string().nullable(),
      type: z.string().min(1).max(96),
      id: z.string().min(1).max(256).optional(),
      task_id: z.string().nullable().optional(),
      run_id: z.string().nullable().optional(),
    })
    .strict(),
  presentation: z
    .object({
      title: z.string().min(1).max(160),
      summary: z.string().max(480),
      status_label: z.string().min(1).max(96),
      highlights: z
        .array(
          z
            .object({
              label: z.string().min(1).max(64),
              value: z.string().max(160),
            })
            .strict(),
        )
        .max(6),
    })
    .strict(),
  data: z.unknown().refine((value) => value !== undefined),
  authority: z
    .object({
      source: z.literal("company_os"),
      payload_schema: z.string().nullable(),
      observed_at: z.string().datetime(),
      snapshot: z.string().nullable(),
      watermark: z.string().nullable(),
      evidence_refs: z.array(evidenceRef).max(32),
    })
    .strict(),
  governance: z
    .object({
      disposition: z.enum([
        "read_only",
        "governed",
        "preview_only",
        "approval_required",
        "refused",
        "unsupported",
      ]),
      result_withheld: z.boolean(),
      approval: z
        .object({
          required: z.literal(true),
          reason: z.string().max(480),
        })
        .strict()
        .optional(),
      refusal: z
        .object({
          reason_code: z.string().min(1).max(160),
          message: z.string().max(480),
          receipt_ref: z.string().min(1).max(256).optional(),
        })
        .strict()
        .optional(),
    })
    .strict(),
  bounds: z
    .object({
      payload_bytes: z.number().int().min(0),
      max_bytes: z.number().int().min(1),
      truncated: z.boolean(),
      returned: z.number().int().min(0).nullable(),
      total: z.number().int().min(0).nullable(),
      limit: z.number().int().min(0).nullable(),
      next_cursor: z.string().nullable(),
      omissions: z.array(z.string().max(240)).max(16),
    })
    .strict(),
  links: z
    .array(
      z
        .object({
          rel: z.enum(["company", "task", "run", "approval", "receipt", "console"]),
          label: z.string().min(1).max(120),
          href: z.string().url().regex(/^https:\/\//),
          id: z.string().min(1).max(256).optional(),
        })
        .strict(),
    )
    .max(8),
} satisfies z.ZodRawShape;
