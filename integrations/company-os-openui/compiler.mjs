import { components, libraryVersion, supportedVersions } from './catalog.mjs';
import { bindingSchema } from './schemas.mjs';
import { validateVisual, MAX_SOURCE_BYTES } from './validate.mjs';
const catalog = new Map(components.map(c=>[c.name,c]));
export const MAX_GROUNDED_BINDINGS = 32;
function onlyKeys(value,keys) { if (!value || typeof value !== 'object' || Array.isArray(value) || Object.keys(value).some(key=>!keys.includes(key))) throw new Error('Invalid compiled visual'); }
export function validateCompiled(document) {
  if (new TextEncoder().encode(JSON.stringify(document)).length>MAX_SOURCE_BYTES) throw new Error('Compiled visual exceeds limit');
  onlyKeys(document,['version','root','bindings']);
  if (!supportedVersions.includes(document.version)) throw new Error('Unsupported visual library version');
  
  onlyKeys(document.bindings,Object.keys(document.bindings ?? {}));
  for (const value of Object.values(document.bindings)) bindingSchema.parse(value);
  let count=0;
  const forms=new Set();
  const inspect=(node,path,depth=0)=>{
    if (!node && path==='root') return;
    if (++count>300 || depth>24) throw new Error('Visual is too complex');
    onlyKeys(node,['key','typeName','props']);
    const component=catalog.get(node.typeName);
    if (node.key!==path || !component) throw new Error('Invalid compiled component');
    const admitted=component.props.parse(node.props);
    if (Object.keys(node.props).some(key=>!(key in admitted))) throw new Error('Unexpected component property');
    if (node.typeName==='Table' && node.props.rows.some(row=>row.length!==node.props.columns.length)) throw new Error('Invalid table');
    if (node.typeName==='GroundedRecord' && !Object.hasOwn(document.bindings,node.props.bindingId)) throw new Error('Unresolved grounded binding');
    if (node.typeName==='Form') { if(forms.has(node.props.id)) throw new Error('Duplicate form id'); forms.add(node.props.id); }
    for (const [i,child] of (node.props.children ?? []).entries()) inspect(child,`${path}.children.${i}`,depth+1);
  };
  inspect(document.root,'root');
  return document;
}
export async function compileVisual(response,{isStreaming=false,resolveBinding}={}) {
  const parsed=validateVisual(response,isStreaming);
  const bindings=Object.create(null);
  const pendingBindings=new Map();
  const resolveBindingOnce=async bindingId => {
    let pending=pendingBindings.get(bindingId);
    if (!pending) {
      if (pendingBindings.size >= MAX_GROUNDED_BINDINGS) throw new Error('Visual uses too many grounded records');
      pending=Promise.resolve(resolveBinding(bindingId)).then(value=>bindingSchema.parse(value));
      pendingBindings.set(bindingId,pending);
    }
    const value=await pending;
    bindings[bindingId]=value;
    return value;
  };
  const copy=async(node,path)=>{
    if(!node) return null;
    const props=JSON.parse(JSON.stringify(node.props));
    if(node.typeName==='GroundedRecord') {
      if(typeof resolveBinding!=='function') throw new Error('Grounded binding resolver required');
      await resolveBindingOnce(props.bindingId);
    }
    if(props.children) props.children=await Promise.all(node.props.children.map((child,i)=>copy(child,`${path}.children.${i}`)));
    return {key:path,typeName:node.typeName,props};
  };
  return validateCompiled({version:libraryVersion,root:await copy(parsed.root,'root'),bindings});
}
