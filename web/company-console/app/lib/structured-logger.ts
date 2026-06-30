type LogLevel = "debug" | "info" | "warn" | "error";

type LogFields = Record<string, unknown>;

function sanitize(value: unknown): unknown {
  if (value instanceof Error) {
    return {
      name: value.name,
      message: value.message,
      stack: value.stack,
    };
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
