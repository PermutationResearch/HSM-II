import { parentPort, workerData } from 'node:worker_threads';
import { DatabaseSync } from 'node:sqlite';
import { aggregateObservation, OBSERVATION_LIMIT } from './tape-observation.mjs';

let database;
let statement;
let cachedRows = [];
let readAt = 0;
parentPort.on('message', ({ id, options, invalidate }) => {
  if (invalidate) { cachedRows = []; readAt = 0; return; }
  try {
    if (!database) {
      database = new DatabaseSync(workerData.path, { readOnly: true });
      statement = database.prepare(`SELECT payload FROM fills WHERE chain_id = ? AND canonical = 1
        ORDER BY block_number DESC, timestamp DESC, id DESC LIMIT ?`);
    }
    if (Date.now() - readAt > 15_000) {
      cachedRows = statement.all(workerData.chainId, OBSERVATION_LIMIT).map(({ payload }) => JSON.parse(payload));
      readAt = Date.now();
    }
    parentPort.postMessage({ id, result: aggregateObservation(cachedRows, options) });
  } catch (error) {
    parentPort.postMessage({ id, error: error.message });
  }
});
