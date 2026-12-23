// A saved rule as one line; the pulse itself is host code (market-desk/research/market-pulse.mjs).
export function describeRule(rule){
 if(!Array.isArray(rule)||rule.length<1||rule.length>2)return null;
 const parts=rule.map(condition=>{
  if(!condition||typeof condition.id!=='string'||!condition.id||condition.id.length>100||!['>','<='].includes(condition.op))return null;
  const right=condition.right_id===undefined?Number.isFinite(condition.value)?String(condition.value):null:typeof condition.right_id==='string'&&condition.right_id&&condition.right_id.length<=100&&condition.value===undefined?condition.right_id:null;
  return right===null?null:`${condition.id} ${condition.op} ${right}`;
 });
 return parts.every(Boolean)?parts.join(' AND '):null;
}
