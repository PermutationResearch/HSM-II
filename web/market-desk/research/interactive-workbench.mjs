import {validateArguments} from '../../research/core/mcp-rpc.mjs';
import {WORKBENCH_TOOLS} from '../../research/core/json-runtime/workbench-tools.mjs';

// A workbench starts from retained evidence, preserving the tool, original arguments, and result provenance.
export function createInteractiveWorkbench({tools,evidence}) {
  const allowed=new Set(WORKBENCH_TOOLS);
  return async function workbench({action,evidence_id,args,thread_id}) {
    const original=evidence.get(evidence_id), available=typeof tools==='function'?tools():tools, tool=available.find(t=>t.name===original.tool);
    if(!allowed.has(original.tool)||!tool) throw Error('This result does not support interactive recalculation.');
    if(action==='describe') return {tool:tool.name,description:tool.description,schema:tool.inputSchema,args:original.args};
    if(action!=='run') throw Error('Unknown workbench action.');
    const problem=validateArguments(tool.inputSchema,args);if(problem)throw Error(problem);
    const payload=await tool.handler(args);if(payload?.error)throw Error(String(payload.error));
    const id=evidence.put({tool:tool.name,args,payload,threadId:thread_id||null});
    if(!id)throw Error('Result could not be retained as evidence.');
    return {tool:tool.name,args,data:payload,evidence_id:id};
  };
}
