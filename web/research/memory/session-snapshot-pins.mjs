// Snapshot metadata comes from retained tool results, including run_code's source receipts.
// Request arguments alone do not establish that a snapshot was read successfully.
export function toolSnapshotPins(value,evidence){
 const pins=[],snapshots=new Set(),receipts=new Set();
 function visit(payload){
  if(!payload||typeof payload!=='object')return;
  const id=payload.snapshot_id??payload.snapshot?.id;
  if(!payload.error&&/^[0-9a-f]{64}$/.test(id??'')&&!snapshots.has(id)){
   snapshots.add(id);pins.push({snapshot_id:id,as_of:payload.evaluated_at??null,outcome_cutoff:payload.outcome_known_at??null});
  }
  // A failed calculation can still have fetched valid point-in-time observations.
  if(payload.kind!=='code_run')return;
  for(const receipt of payload.receipts??[]){
   if(!receipt.evidence_id||receipts.has(receipt.evidence_id))continue;
   receipts.add(receipt.evidence_id);
   const saved=evidence.get(receipt.evidence_id);
   if(saved.tool!==receipt.tool||JSON.stringify(saved.args)!==JSON.stringify(receipt.args??{}))throw Error('Snapshot receipt evidence identity differs');
   visit(saved.payload);
  }
 }
 const rpc=value?.name&&value?.result;
 visit(rpc?(rpc.error||rpc.result?.isError?null:rpc.result?.structuredContent):value);
 return pins;
}
