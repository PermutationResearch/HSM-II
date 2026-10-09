import { z } from 'zod/v4';
export const identifier = z.string().regex(/^[A-Za-z][A-Za-z0-9_-]{0,63}$/).refine(value => !["constructor", "prototype", "__proto__"].includes(value), "Unsafe identifier");
export const fieldSchema = z.object({
  name: identifier, label: z.string().min(1).max(500), type: z.enum(['text','textarea','number','select','checkbox']),
  initialValue: z.union([z.string().max(8000),z.number().finite(),z.boolean()]).optional(),
  required: z.boolean().optional(), options: z.array(z.string().max(500)).min(1).max(40).optional(),
  min: z.number().finite().optional(), max: z.number().finite().optional(),
}).strict().superRefine((field,ctx) => {
  if (field.type === 'select' && !field.options) ctx.addIssue({code:'custom',message:'Select needs options'});
  if (field.min != null && field.max != null && field.min > field.max) ctx.addIssue({code:'custom',message:'Invalid range'});
  if (field.initialValue !== undefined) { try { validateFormValues([field],{[field.name]:field.initialValue},{partial:true}); } catch { ctx.addIssue({code:'custom',message:'Invalid initial value'}); } }
});
export const formSchema = z.object({id:identifier.max(48),title:z.string().max(8000),fields:z.array(fieldSchema).min(1).max(40),submitLabel:z.string().min(1).max(100)}).strict().refine(form => new Set(form.fields.map(f=>f.name)).size === form.fields.length,'Duplicate fields');
export function initialFormValues(fields) { return Object.fromEntries(fields.map(f => [f.name,f.initialValue ?? (f.type === 'checkbox' ? false : '')])); }
export function validateFormValues(form, values, {partial=false}={}) {
  const fields=Array.isArray(form)?form:form.fields;
  if (new TextEncoder().encode(JSON.stringify(values)).length>4096) throw new Error('Form values exceed limit');
  if (!values || typeof values !== 'object' || Array.isArray(values) || Object.keys(values).some(key=>!fields.some(f=>f.name===key))) throw new Error('Invalid form values');
  const clean = {};
  for (const field of fields) {
    if (partial && !Object.hasOwn(values,field.name)) continue;
    const value = values[field.name] ?? (field.type === 'checkbox' ? false : '');
    if (!partial && field.required && (value === '' || (field.type === 'checkbox' && value !== true))) throw new Error(`${field.label} is required`);
    if (field.type === 'checkbox') { if (typeof value !== 'boolean') throw new Error('Invalid checkbox'); }
    else if (field.type === 'number' && value !== '') { if (typeof value !== 'number' || !Number.isFinite(value) || Math.abs(value)>1e15 || (field.min!=null && value<field.min) || (field.max!=null && value>field.max)) throw new Error('Invalid number'); }
    else if (typeof value !== 'string' || value.length>8000 || (field.type==='select' && value!=='' && !field.options?.includes(value))) throw new Error('Invalid field value');
    clean[field.name] = value;
  }
  return clean;
}
export function parseFormProps(value) { return formSchema.parse(value); }
