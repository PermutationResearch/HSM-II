const MAX_SCOPED_TOOLS = 40;
const TOOL_NAME = /^[A-Za-z0-9_-]{1,128}$/;

/**
 * Parse the broker-owned MCP tool scope. An absent value preserves the full
 * standalone server catalog; a present value is strict and fail-closed.
 */
export function parseCompanyOsMcpToolScope(raw: string | undefined): Set<string> | null {
  if (raw === undefined) return null;

  const names = raw.split(",").map((name) => name.trim()).filter(Boolean);
  if (names.length === 0) throw new Error("Company OS MCP tool scope must not be empty");
  if (names.length > MAX_SCOPED_TOOLS) {
    throw new Error(`Company OS MCP tool scope exceeds ${MAX_SCOPED_TOOLS} tools`);
  }

  const scope = new Set<string>();
  for (const name of names) {
    if (!TOOL_NAME.test(name)) throw new Error(`Invalid Company OS MCP tool name: ${name}`);
    if (scope.has(name)) throw new Error(`Duplicate Company OS MCP tool name: ${name}`);
    scope.add(name);
  }
  return scope;
}

export function assertCompanyOsMcpToolScopeSatisfied(
  scope: Set<string> | null,
  registered: Set<string>,
): void {
  if (scope === null) return;
  const unknown = [...scope].filter((name) => !registered.has(name));
  if (unknown.length > 0) {
    throw new Error(`Unknown Company OS MCP tool scope: ${unknown.join(",")}`);
  }
}
