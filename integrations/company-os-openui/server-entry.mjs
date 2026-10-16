import { compileVisual } from './compiler.mjs';
import { parseFormProps, validateFormValues } from './form-values.mjs';
import { decodeOpenUISurface } from '../../web/company-console/app/lib/openui-surface-storage.ts';
import { handleOpenUI, OpenUIRequestError } from '../../web/company-console/app/lib/openui-server.ts';

// Backend calls cross a JSON boundary; object key order is not part of that contract.
// Keep field presence, array order, scalar types and opaque strings exact.
function sameJson(left, right) {
  if (left === right) return true;
  if (left === null || right === null || typeof left !== typeof right) return false;
  if (typeof left !== 'object') return false;
  if (Array.isArray(left) || Array.isArray(right)) {
    return Array.isArray(left) && Array.isArray(right) && left.length === right.length
      && left.every((value, index) => sameJson(value, right[index]));
  }
  const keys = Object.keys(left);
  return keys.length === Object.keys(right).length
    && keys.every(key => Object.prototype.hasOwnProperty.call(right, key) && sameJson(left[key], right[key]));
}

// A bounded request/response trampoline keeps all authority and IO in Rust.
// The compiler process receives inert JSON only; it has no credentials or database access.
export async function dispatch(input) {
  const responses = input.responses ?? [];
  let cursor = 0;
  try {
    if (input.kind === 'validate-event') {
      const snapshot = decodeOpenUISurface({ content: input.content });
      if (!snapshot) throw new Error('Invalid interactive Surface snapshot');
      const document = await compileVisual(snapshot.source, { resolveBinding: async id => {
        if (!/^(?:task|memory):[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(id)) throw new Error('Unsupported record binding');
        return {title:'',fields:[]};
      } });
      const forms = [];
      const visit = node => { if (!node) return; if (node.typeName === 'Form') forms.push(parseFormProps(node.props)); node.props.children?.forEach(visit); };
      visit(document.root);
      const declared = input.content.tree.children.filter(node => node.type === 'input');
      if (declared.length !== forms.length || forms.some(form => !declared.some(node => node.key === `form-${form.id}`))) throw new Error('Stored form declarations do not match compiled source');
      const form = forms.find(form => input.nodeKey === `form-${form.id}`);
      if (!form) throw new Error('Unknown form');
      if (!['surface.change','surface.submit'].includes(input.eventType)) throw new Error('Unsupported form event');
      validateFormValues(form, JSON.parse(input.input), {partial:input.eventType === 'surface.change'});
      return {result:{valid:true}};
    }
    const result = await handleOpenUI(input.request, async (method, path, body) => {
      if (path.at(-1) === 'agent-chat') return {}; // Native host resumes the admitted thread.
      const call = { method, path, ...(body === undefined ? {} : { body }) };
      const cached = responses[cursor++];
      if (!cached) throw Object.assign(new Error('Backend read required'), { call });
      if (!sameJson(cached.call, call)) throw new Error('Compiler backend transcript mismatch');
      return cached.result;
    });
    return { result };
  } catch (error) {
    if (error.call) return { call: error.call };
    return { error: error.message, status: error instanceof OpenUIRequestError ? error.status : 400 };
  }
}
