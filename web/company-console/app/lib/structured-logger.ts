type LogLevel = "debug" | "info" | "warn" | "error";

import type { JsonValue } from "@/app/lib/json-value";

type LogFields = Record<string, JsonValue | Error>;
type ErrorLogValue = { name: string; message: string; stack?: string };

function sanitize(value: JsonValue | Error): JsonValue | ErrorLogValue {
  if (value instanceof Error) {
    const result: ErrorLogValue = {
      name: value.name,
      message: value.message,
    };
    if (value.stack) result.stack = value.stack;
    return result;
  }
  return value;
}

function writeStructuredLog(scope: string, level: LogLevel, event: string, fields: LogFields = {}) {
  const row = {
    ts: new Date().toISOString(),
    level,
    scope,
    event,
    ...Object.fromEntries(Object.entries(fields).map(([key, value]) => [key, sanitize(value)])),
  };
  const line = JSON.stringify(row);
  if (level === "error") console.error(line);
  else if (level === "warn") console.warn(line);
  else if (level === "debug") console.debug(line);
  else console.info(line);
}

export function createStructuredLogger(scope: string) {
  return {
    debug(event: string, fields?: LogFields) {
      writeStructuredLog(scope, "debug", event, fields);
    },
    info(event: string, fields?: LogFields) {
      writeStructuredLog(scope, "info", event, fields);
    },
    warn(event: string, fields?: LogFields) {
      writeStructuredLog(scope, "warn", event, fields);
    },
    error(event: string, fields?: LogFields) {
      writeStructuredLog(scope, "error", event, fields);
    },
  };
}
