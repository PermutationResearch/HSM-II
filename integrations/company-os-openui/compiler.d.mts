export interface CompiledNode { key:string; typeName:string; props:Record<string,unknown> & {children?:CompiledNode[]}; }
export interface GroundedBinding {title:string;fields:{label:string;value:string}[];}
export interface CompiledVisual {version:string;root:CompiledNode|null;bindings:Record<string,GroundedBinding>;}
export function compileVisual(response:string,options?:{isStreaming?:boolean;resolveBinding?:(id:string)=>Promise<GroundedBinding>|GroundedBinding}):Promise<CompiledVisual>;
export function validateCompiled(document:unknown):CompiledVisual;
