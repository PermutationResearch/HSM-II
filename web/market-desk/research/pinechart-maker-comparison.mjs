import { replayMakerBytes } from './pinechart-maker-catalog.mjs';

// A comparison uses only saved runs on identical evidence and a matching engine.
export async function compareMakerExperiments({jobs,project,ids}) {
  if(!Array.isArray(ids)||ids.length<2||ids.length>8||new Set(ids).size!==ids.length||ids.some(id=>typeof id!=='string'||!id||id.length>100))throw Error('Choose 2–8 distinct saved experiments');
  const saved=ids.map(id=>jobs.getMakerExperiment(id));
  if(saved.some(item=>!item))throw Error('Maker experiment not found');
  const first=saved[0],engine=JSON.stringify(first.result.engine),sha256=first.snapshot.sha256;
  if(saved.some(item=>item.snapshot.sha256!==sha256||JSON.stringify(item.result.engine)!==engine))throw Error('Experiments must use the same recording and engine');
  if(saved.reduce((count,item)=>count+(item.request.scenarios?.length||0),0)>8)throw Error('A comparison can contain at most 8 scenarios');
  const results=[];
  for(const item of saved){
    const bytes=jobs.getMakerRecording(item.id);if(!bytes)throw Error('Retained recording unavailable');
    const current=await replayMakerBytes({project,bytes,expected_file_sha256:sha256,scenarios:item.request.scenarios});
    if(JSON.stringify(current.engine)!==engine||JSON.stringify(current.recording)!==JSON.stringify(item.result.recording)||JSON.stringify(current.results)!==JSON.stringify(item.result.results))throw Error('A saved experiment did not reproduce under the current engine');
    for(const row of current.results)results.push({...row,name:`${row.name} · ${item.id}`});
  }
  return {schema:'pinechart-maker-replay/v1',recording:first.result.recording,engine:first.result.engine,snapshot_sha256:sha256,verification:'recomputed',experiments:saved.map(({id,question,created_at})=>({id,question,created_at})),results,note:'Exploratory modeled replays on the same retained recording and engine, not observed fills or independent forward validation. Gaps, settlement, queue and execution assumptions remain material.'};
}
