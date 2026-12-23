// A typed, deterministic table representation: each field is JSON encoded and pipe is escaped.
const cell = value => JSON.stringify(value).replaceAll('|', '\\u007c');
export function compactTable(rows) {
  if (!Array.isArray(rows) || !rows.length || !rows.every(r => r && typeof r === 'object' && !Array.isArray(r))) return null;
  const columns = Object.keys(rows[0]);
  if (!columns.length || columns.length > 40 || rows.some(r => Object.keys(r).length !== columns.length || columns.some(k => !Object.hasOwn(r,k) || (r[k] !== null && !['string','boolean','number'].includes(typeof r[k])) || (typeof r[k] === 'number' && !Number.isFinite(r[k]))))) return null;
  return '@schema:' + columns.map(cell).join('|') + '\n' + rows.map(row => columns.map(k => cell(row[k])).join('|')).join('\n');
}
export function parseCompactTable(text) {
  const [header,...lines]=text.split('\n');if(!header.startsWith('@schema:'))throw new Error('Invalid compact table');
  const columns=header.slice(8).split('|').map(JSON.parse);
  return lines.map(line=>{const values=line.split('|').map(JSON.parse);if(values.length!==columns.length)throw new Error('Invalid compact row');return Object.fromEntries(columns.map((c,i)=>[c,values[i]]));});
}
