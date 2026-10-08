import { isJsonObject, isJsonString, type JsonObject, type JsonValue } from "@/app/lib/json-value";
export type ApplicationField = { kind: "string" | "number" | "boolean" | "reference"; required?: boolean; references?: string };
export type ApplicationScreen = { id: string; title: string; kind: "form" | "table" | "dashboard"; model: string; fields: string[]; submit_function?: string; delete_function?: string };
export type ApplicationView = {
  version: number;
  revision: number;
  models: Record<string, { fields: Record<string, ApplicationField> }>;
  screens: ApplicationScreen[];
  records: Record<string, JsonObject[]>;
  history?: { revision: number; predecessor: number | null; functions: string[]; models: string[]; screens: string[]; changes: string[] }[];
  checkpoints?: { name: string; revision: number }[];
};

function object(value: JsonValue | undefined): JsonObject {
  if (value === undefined || !isJsonObject(value)) throw new Error("Invalid application response");
  return value;
}

/** Render only validated descriptors from the installed active revision. */
export function applicationView(payload: JsonValue): ApplicationView | null {
  const envelope = object(payload);
  // Lifecycle results wrap their actual value in output.
  const result = envelope.entry !== undefined ? envelope : object(envelope.output ?? envelope.result ?? payload);
  if (result.entry === null) return null;
  const entry = object(result.entry);
  const world = object(entry.value);
  if (world.schema !== "hsm.company_os.application_world.v1" || !Array.isArray(world.revisions)
      || !Number.isInteger(world.active) || !Number.isInteger(entry.valueVersion)) throw new Error("Invalid application world");
  const active = Number(world.active);
  const program = object(object(world.revisions[active]).program);
  const models = object(program.models ?? {});
  const screens = program.screens ?? [];
  if (!Array.isArray(screens) || screens.length > 32) throw new Error("Invalid application screens");
  for (const value of screens) {
    const screen = object(value);
    if (!isJsonString(screen.id) || !isJsonString(screen.title) || !isJsonString(screen.model)
        || !["form", "table", "dashboard"].includes(String(screen.kind)) || !Array.isArray(screen.fields)
        || screen.fields.some(field => !isJsonString(field)) || !Object.hasOwn(models, screen.model)) throw new Error("Invalid screen binding");
  }
  const state = world.state && isJsonObject(world.state) ? world.state : {};
  const revisions = world.revisions;
  const history = revisions.map((value, index) => {
    const revision = object(value);
    const installed = object(revision.program);
    const predecessor = Number.isInteger(revision.predecessor) ? Number(revision.predecessor) : null;
    const previous = predecessor === null ? {} : object(object(revisions[predecessor]).program);
    const changes: string[] = [];
    for (const category of ["functions", "models"] as const) {
      const before = object(previous[category] ?? {});
      const after = object(installed[category] ?? {});
      for (const name of new Set([...Object.keys(before), ...Object.keys(after)])) {
        if (!Object.hasOwn(before, name)) changes.push(`Added ${category}: ${name}`);
        else if (!Object.hasOwn(after, name)) changes.push(`Removed ${category}: ${name}`);
        else if (JSON.stringify(before[name]) !== JSON.stringify(after[name])) changes.push(`Changed ${category}: ${name}`);
      }
    }
    if (JSON.stringify(previous.screens ?? []) !== JSON.stringify(installed.screens ?? [])) changes.push("Changed screen definitions");
    return { revision: index + 1, predecessor: Number.isInteger(revision.predecessor) ? Number(revision.predecessor) + 1 : null,
      functions: Object.keys(object(installed.functions ?? {})), models: Object.keys(object(installed.models ?? {})),
      screens: Array.isArray(installed.screens) ? installed.screens.map(value => String(object(value).title)) : [], changes };
  });
  const checkpoints = Array.isArray(world.checkpoints) ? world.checkpoints.map(value => {
    const checkpoint = object(value);
    if (!isJsonString(checkpoint.name) || !Number.isInteger(checkpoint.revision)) throw new Error("Invalid application checkpoint");
    return { name: checkpoint.name, revision: Number(checkpoint.revision) + 1 };
  }) : [];
  // SAFETY: installed descriptors were validated by the native kernel and the binding checks above.
  return { version: Number(entry.valueVersion), revision: active + 1,
    models: models as ApplicationView["models"], screens: screens as ApplicationScreen[],
    records: object(state.records ?? {}) as ApplicationView["records"], history, checkpoints };
}

/** Build only the explicit recovery operations exposed to authenticated humans. */
export function recoveryAction(value: JsonValue): JsonObject {
  const request = object(value);
  if (request.action === "rollback") return { action: "rollback" };
  if (request.action === "checkpoint" || request.action === "restore") {
    if (!isJsonString(request.name) || !request.name.trim() || request.name.length > 128) throw new Error("Invalid checkpoint name");
    if (request.action === "restore" && request.confirmDataRestore !== true) throw new Error("Confirm replacement of application code and data");
    return { action: request.action, name: request.name };
  }
  if (request.action === "fork" && isJsonString(request.target_application_id) && /^[A-Za-z0-9_.:-]{1,256}$/.test(request.target_application_id)) {
    return { action: "fork", target_application_id: request.target_application_id };
  }
  throw new Error("Unsupported recovery operation");
}

export function screenInput(view: ApplicationView, screen: ApplicationScreen, values: Record<string, string>, id: string): JsonObject {
  const input: JsonObject = { id };
  for (const name of screen.fields) {
    if (name === "id") continue;
    const field = view.models[screen.model].fields[name];
    if (!field) throw new Error("Unknown form field");
    const value = values[name] ?? "";
    if (!value && !field.required) continue;
    if (!value && field.required) throw new Error(`${name} is required`);
    if (field.kind === "number") {
      const parsed = Number(value);
      if (!Number.isFinite(parsed)) throw new Error(`${name} must be a number`);
      input[name] = parsed;
    } else if (field.kind === "boolean") {
      if (!["true", "false"].includes(value)) throw new Error(`${name} must be true or false`);
      input[name] = value === "true";
    } else input[name] = value;
  }
  return input;
}
