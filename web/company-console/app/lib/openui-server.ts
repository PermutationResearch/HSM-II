import { isRecordValue, isStringValue, isNumberValue, type JsonObject, type JsonValue } from "./json-value";
import { compileVisual, type CompiledNode, type CompiledVisual } from '../../../../integrations/company-os-openui/compiler.mjs';
import { validateFormValues, parseFormProps, type FormProps } from '../../../../integrations/company-os-openui/form-values.mjs';
import { parseCompanySurface, type CompanySurfaceDocument } from './company-surface';
import { decodeOpenUISurface, encodeOpenUISurface } from './openui-surface-storage';

export type OpenUIBackend = (method: string, path: string[], body?: JsonValue) => Promise<JsonValue>;
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
export class OpenUIRequestError extends Error {
  status: number;
  constructor(message: string, status = 400) { super(message); this.status = status; }
}
function object<T>(value: T): JsonObject {
  if (!isRecordValue(value)) throw new OpenUIRequestError('Expected an object');
  return value;
}
function id<T>(value: T): string {
  if (!isStringValue(value) || !uuid.test(value)) throw new OpenUIRequestError('Invalid record identity');
  return value;
}
function text<T>(value: T, limit = 262144): string {
  if (!isStringValue(value) || new TextEncoder().encode(value).length > limit) throw new OpenUIRequestError('Invalid or oversized text');
  return value;
}
function forms(document: CompiledVisual): FormProps[] {
  const found: FormProps[] = [];
  const visit = (node: CompiledNode | null) => {
    if (!node) return;
    if (node.typeName === 'Form') found.push(parseFormProps(node.props));
    node.props.children?.forEach(visit);
  };
  visit(document.root);
  return found;
}
function cleanState<T>(document: CompiledVisual, value: T) {
  const state = object(value);
  const definitions = new Map(forms(document).map(form => [form.id, form]));
  const result: Record<string, Record<string, string | number | boolean>> = {};
  for (const [key, values] of Object.entries(state)) {
    const definition = definitions.get(key);
    if (!definition) throw new OpenUIRequestError('Unknown form state');
    result[key] = validateFormValues(definition, values, { partial: true });
  }
  return result;
}

/** All data access uses the existing authenticated Company OS proxy. */
export async function handleOpenUI<T>(value: T, backend: OpenUIBackend) {
  const request = object(value);
  const operation = request.operation;
  const companyId = request.companyId === undefined ? undefined : id(request.companyId);
  const base = companyId ? ['companies', companyId] : [];
  const compile = (source: string, isStreaming = false) => compileVisual(source, {
    isStreaming,
    resolveBinding: async bindingId => {
      if (!companyId) throw new OpenUIRequestError('A company session is required for grounded data', 403);
      const [kind, recordId] = bindingId.split(':');
      id(recordId);
      if (kind !== 'task' && kind !== 'memory') throw new OpenUIRequestError('Unsupported record binding');
      const response = object(await backend('GET', [...base, kind === 'task' ? 'tasks' : 'memory', recordId]));
      const record = kind === 'memory' ? object(response.entry) : response;
      // Only allowlisted fields enter the visual; credentials, arbitrary URLs,
      // tool instructions, metadata and private model text never pass through.
      const title = text(record.title ?? (kind === 'task' ? 'Task' : 'Company memory'), 8000);
      const keys = kind === 'task' ? ['state', 'priority', 'owner_persona'] : ['body', 'scope'];
      return { title, fields: [
        { label: 'Record', value: bindingId },
        ...keys.flatMap(key => isStringValue(record[key]) || isNumberValue(record[key])
          ? [{ label: key, value: String(record[key]).slice(0, 8000) }] : []),
      ] };
    },
  });
  if (operation === 'compile') {
    if (companyId) await backend('GET', [...base, 'surfaces']);
    return { document: await compile(text(request.source), request.isStreaming === true) };
  }
  if (!companyId) throw new OpenUIRequestError('A company session is required', 403);
  if (operation === 'publish') {
    const source = text(request.source);
    const document = await compile(source);
    const state = cleanState(document, request.state ?? {});
    const options: Parameters<typeof encodeOpenUISurface>[1] = {
      title: text(request.title, 256), runId: id(request.runId), formIds: forms(document).map(form => form.id),
    };
    if (request.taskId) options.taskId = id(request.taskId);
    const content = encodeOpenUISurface({ schema: 'company-os-openui.snapshot.v1', source, state }, options);
    return backend('POST', [...base, 'surfaces'], { idempotencyKey: text(request.idempotencyKey, 128), content });
  }
  const surfaceId = id(request.surfaceId);
  const stored = parseCompanySurface(await backend('GET', [...base, 'surfaces', surfaceId]));
  if (!stored || stored.companyId !== companyId) throw new OpenUIRequestError('Invalid company Surface binding', 403);
  const snapshot = decodeOpenUISurface(stored);
  if (!snapshot) throw new OpenUIRequestError("Invalid interactive Surface snapshot");
  const document = await compile(snapshot.source);
  const definitions = forms(document);
  assertInputNodes(stored, definitions);
  if (operation === 'read') {
    const draft = object(await backend('GET', [...base, 'surfaces', surfaceId, 'input-state']));
    const state = cleanState(document, snapshot.state);
    const inputs = object(draft.state);
    for (const form of definitions) {
      const saved = inputs[`form-${form.id}`];
      if (isStringValue(saved)) state[form.id] = validateFormValues(form, JSON.parse(saved), { partial: true });
    }
    if (draft.revision !== stored.revision) throw new OpenUIRequestError('Surface changed while loading; retry', 409);
    return { document, state, surface: { id: stored.id, companyId, revision: stored.revision, title: stored.content.title, provenance: stored.provenance } };
  }
  if (operation !== 'save' && operation !== 'submit') throw new OpenUIRequestError('Unsupported visual operation');
  const formId = text(request.formId, 48);
  const form = definitions.find(candidate => candidate.id === formId);
  if (!form) throw new OpenUIRequestError('Unknown form');
  const values = validateFormValues(form, request.values, { partial: operation === 'save' });
  if (!Number.isSafeInteger(request.expectedRevision) || Number(request.expectedRevision) < 1) throw new OpenUIRequestError('Invalid revision');
  // Future revisions have not been compiled. Older revisions still reach the
  // atomic idempotency replay seam so accepted submissions can safely retry.
  if (Number(request.expectedRevision) > stored.revision) throw new OpenUIRequestError('Surface revision was not compiled; reload before submitting', 409);
  const event = object(await backend('POST', [...base, 'surfaces', surfaceId, 'events'], {
    idempotencyKey: text(request.idempotencyKey, 128), expectedRevision: request.expectedRevision,
    eventType: operation === 'submit' ? 'surface.submit' : 'surface.change',
    nodeKey: `form-${formId}`, input: JSON.stringify(values),
  }));
  if (operation === 'submit') {
    const threadId = id(event.threadId);
    try {
      await backend('POST', [...base, 'agent-chat'], { operation: 'obtain', thread_id: threadId, message: '' });
    } catch (cause) {
      // Queue admission already succeeded. Preserve the original attempt for
      // retry instead of presenting a resume conflict as failed admission.
      throw new OpenUIRequestError(`Response queued, but agent processing could not resume: ${cause instanceof Error ? cause.message : 'resume unavailable'}`, 503);
    }
  }
  return event;
}

function assertInputNodes(surface: CompanySurfaceDocument, definitions: FormProps[]) {
  if (surface.content.tree.type !== 'stack') throw new OpenUIRequestError('Invalid visual Surface');
  const inputs = surface.content.tree.children.filter(node => node.type === 'input');
  if (inputs.length !== definitions.length || definitions.some(form => !inputs.some(node => node.key === `form-${form.id}` && node.type === 'input' && node.maxLength === 4096))) {
    throw new OpenUIRequestError('Stored form declarations do not match compiled source');
  }
}
