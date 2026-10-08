import { createHash, randomUUID } from 'node:crypto';
import { mkdir, open, readFile, readdir, rename, unlink, stat } from 'node:fs/promises';
import { join } from 'node:path';

const sessions = new WeakMap();
export function effectKey(item) { return `${item.company_id}:${item.id}`; }
function filename(directory, key) { return join(directory, `${createHash('sha256').update(key).digest('hex')}.json`); }

export async function settlementStore(config) {
  if (sessions.has(config)) return sessions.get(config);
  const records = new Map();
  if (config.settlementDirectory) {
    await mkdir(config.settlementDirectory, { recursive: true, mode: 0o700 });
    const info = await stat(config.settlementDirectory);
    if (process.platform !== 'win32' && ((info.mode & 0o077) !== 0 || info.uid !== process.getuid())) throw new Error('settlement directory must be private and owned by this user');
    for (const name of await readdir(config.settlementDirectory)) {
      if (!/^[a-f0-9]{64}\.json$/.test(name)) continue;
      const record = JSON.parse(await readFile(join(config.settlementDirectory, name), 'utf8'));
      if (!record.item?.id || !record.item?.company_id || !record.claimToken) throw new Error('invalid gateway settlement record');
      if (filename(config.settlementDirectory, effectKey(record.item)) !== join(config.settlementDirectory, name)) throw new Error('gateway settlement identity mismatch');
      records.set(effectKey(record.item), record);
    }
  }
  sessions.set(config, records);
  return records;
}

export async function saveSettlement(config, records, record) {
  const key = effectKey(record.item);
  if (config.settlementDirectory) {
    const destination = filename(config.settlementDirectory, key);
    const temporary = `${destination}.${randomUUID()}.tmp`;
    const file = await open(temporary, 'wx', 0o600);
    try { await file.writeFile(JSON.stringify(record)); await file.sync(); }
    finally { await file.close(); }
    await rename(temporary, destination);
    const directory = await open(config.settlementDirectory, 'r');
    try { await directory.sync(); } finally { await directory.close(); }
  }
  records.set(key, record);
}

export async function removeSettlement(config, records, key) {
  if (config.settlementDirectory) {
    await unlink(filename(config.settlementDirectory, key));
    const directory = await open(config.settlementDirectory, 'r');
    try { await directory.sync(); } finally { await directory.close(); }
  }
  records.delete(key);
}
