// Number-pinned RPC reads are bracketed by the canonical hash. A provider
// reorg during the reads invalidates the bundle; no partial result is published.
const height = value => typeof value === 'number' ? value : Number.parseInt(value, 16);
function validHeader(header, expected = null) {
  if (!header || !/^0x[0-9a-f]{64}$/i.test(header.hash || '') || !Number.isSafeInteger(height(header.number)) || height(header.number) < 0 || (expected !== null && height(header.number) !== expected)) throw new Error('missing or mismatched block header');
  return header;
}
export async function readBlockSnapshot(rpc, read, { confirmations = 20, block = null, preferSafe = true, chainId = null } = {}) {
  if (chainId !== null && Number(await rpc('eth_chainId', [])) !== chainId) throw new Error('snapshot RPC chain mismatch');
  let header = block, confirmation = block ? 'explicit-block' : 'safe';
  if (!header) {
    if (preferSafe) { try { header = await rpc('eth_getBlockByNumber', ['safe', false]); } catch { header = null; } }
    if (!header) {
      const latest = validHeader(await rpc('eth_getBlockByNumber', ['latest', false]));
      const target = Math.max(0, height(latest.number) - confirmations);
      header = await rpc('eth_getBlockByNumber', [`0x${target.toString(16)}`, false]);
      confirmation = `confirmation-depth-${confirmations}`;
    }
  }
  validHeader(header);
  const number = height(header.number), tag = `0x${number.toString(16)}`;
  const pinned = (method, params = []) => {
    if (method === 'eth_call' || method === 'eth_getBalance' || method === 'eth_getCode') return rpc(method, [params[0], tag]);
    return rpc(method, params);
  };
  const value = await read(pinned, { ...header, number: tag });
  const after = validHeader(await rpc('eth_getBlockByNumber', [tag, false]), number);
  if (after.hash.toLowerCase() !== header.hash.toLowerCase()) throw new Error('snapshot block changed during reads');
  return { value, snapshot: { block_number: number, block_hash: header.hash.toLowerCase(), timestamp: height(header.timestamp), confirmation, read_at: Math.floor(Date.now() / 1000), trust: 'provider-testimony' } };
}

export async function fetchConsistentBlock(rpc, number, { hash = null, topics = null, byHash = false } = {}) {
  if (!Number.isSafeInteger(number) || number < 0) throw new TypeError('invalid block number');
  const tag = `0x${number.toString(16)}`;
  const block = validHeader(await rpc('eth_getBlockByNumber', [tag, true]), number);
  if (hash && block.hash.toLowerCase() !== hash.toLowerCase()) throw new Error('requested block hash mismatch');
  if (!Array.isArray(block.transactions)) throw new Error('missing transaction metadata');
  const filter = byHash ? { blockHash: block.hash } : { fromBlock: tag, toBlock: tag };
  if (topics) filter.topics = [topics];
  const logs = await rpc('eth_getLogs', [filter]);
  if (!Array.isArray(logs)) throw new Error('missing block logs');
  if (logs.some(log => log.removed || log.blockHash?.toLowerCase() !== block.hash.toLowerCase() || height(log.blockNumber) !== number)) throw new Error('block log hash/height mismatch');
  const after = validHeader(await rpc('eth_getBlockByNumber', [tag, false]), number);
  if (after.hash.toLowerCase() !== block.hash.toLowerCase()) throw new Error('block changed during log fetch');
  return { block, logs, trust: byHash ? 'hash-pinned' : 'provider-testimony' };
}
