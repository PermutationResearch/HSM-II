import { replayPinechartRecording } from './pinechart-maker-replay.mjs';

const [project,recording,scenarioJson,expected_file_sha256]=process.argv.slice(2);
if(!project||!recording||!scenarioJson||process.argv.length<5||process.argv.length>6){
  console.error('Usage: node pinechart-maker-replay-cli.mjs PINECHART_PROJECT RECORDING.jsonl[.gz] SCENARIOS_JSON [EXPECTED_FILE_SHA256]');
  process.exitCode=2;
} else {
  try {console.log(JSON.stringify(await replayPinechartRecording({project,recording,scenarios:JSON.parse(scenarioJson),expected_file_sha256})));}
  catch(error){console.error(`Replay failed: ${error.message}`);process.exitCode=1;}
}
