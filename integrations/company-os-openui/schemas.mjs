import { z } from "zod/v4";
const seats = z.number().int().min(1).max(100000);
export const pricingSchema = z.object({
  title: z.string().max(8000),
  initialSeats: seats,
  minSeats: seats,
  maxSeats: seats,
  unitPrice: z.number().finite().min(0).max(1000000),
  currency: z.enum(["USD", "CAD", "EUR", "GBP"]),
  caption: z.string().max(8000).describe("Price source, billing period, and whether illustrative"),
}).refine(p => p.minSeats <= p.initialSeats && p.initialSeats <= p.maxSeats, { message: "Initial seats must be within the range" });

export const bindingSchema = z.object({title:z.string().max(8000),fields:z.array(z.object({label:z.string().max(500),value:z.string().max(8000)}).strict()).max(80)}).strict();
export const groundedRecordSchema = z.object({bindingId:z.string().max(100).regex(/^(?:[A-Za-z][A-Za-z0-9_-]{0,63}|(?:task|memory):[0-9a-fA-F-]{36})$/)}).strict();
