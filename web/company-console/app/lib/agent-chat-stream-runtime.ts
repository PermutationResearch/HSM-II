import type { JsonValue } from "@/app/lib/json-value";

export type NdjsonLineValue = JsonValue | undefined;
export type NdjsonLine = { [key: string]: NdjsonLineValue };
export type NdjsonLineWriter = (obj: NdjsonLine) => Promise<void>;
