import { closeSync, fstatSync, openSync, readSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const LOG_NAME = /^pipeline-(premarket|postmarket|weekly)-(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})Z\.log$/;
const DONE = /=== Thelma Finance pipeline done at .* ===/;
// A run whose log stopped growing this long ago without "done" or a traceback did not finish
// (run-pipeline.sh exits on the first failing step, such as the frontend build, without a traceback).
export const STOPPED_AFTER_SECONDS = 6 * 3600;
// How far back to look for the last good run.
const SUCCESS_SEARCH_LIMIT = 200;

const runTime = name => { const m = LOG_NAME.exec(name); return m ? `${m[2]}-${m[3]}-${m[4]}T${m[5]}:${m[6]}:${m[7]}Z` : null; };

function readTail(path) {
  let fd;
  try {
    fd=openSync(path,'r');
    const stat=fstatSync(fd), length=Math.min(stat.size,65536), buffer=Buffer.alloc(length);
    const read=readSync(fd,buffer,0,length,stat.size-length);
    return { tail: buffer.subarray(0,read).toString('utf8'), modifiedMs: stat.mtimeMs };
  } finally { if(fd!==undefined) closeSync(fd); }
}

// Pipeline output can contain provider data; expose categories, never log text.
export function readThelmaPipelineHealth(directory, now=Date.now()/1000) {
  let names;
  try { names=readdirSync(directory).filter(name=>LOG_NAME.test(name)); }
  catch { return {status:'unavailable'}; }
  names.sort((a,b)=>b.slice(-20).localeCompare(a.slice(-20)));
  const filename=names[0];
  if (!filename) return {status:'no_runs'};
  let report;
  try {
    const { tail, modifiedMs }=readTail(join(directory,filename));
    let status='incomplete', failure,missing_module;
    if (DONE.test(tail)) status='ok';
    else if (/Traceback \(most recent call last\):/.test(tail)) {
      status='failed';
      failure=/ModuleNotFoundError: No module named/.test(tail)?'missing_python_dependency':'python_exception';
      const moduleMatch=/ModuleNotFoundError: No module named ['"]([A-Za-z_][A-Za-z0-9_.]{0,99})['"]/.exec(tail);if(moduleMatch)missing_module=moduleMatch[1];
    } else if (now-modifiedMs/1000>STOPPED_AFTER_SECONDS) { status='failed'; failure='stopped_without_finishing'; }
    report={status,filename,kind:LOG_NAME.exec(filename)[1],started_at:runTime(filename),...(failure?{failure}:{}),...(missing_module?{missing_module}:{})};
  } catch { return {status:'unavailable',filename}; }
  // The last good run says how old THELMA's data is, whatever the latest run did.
  let last_success=null;
  for (const name of names.slice(0,SUCCESS_SEARCH_LIMIT)) {
    try { if (DONE.test(readTail(join(directory,name)).tail)) { last_success={filename:name,kind:LOG_NAME.exec(name)[1],started_at:runTime(name)}; break; } } catch {}
  }
  const age_days=last_success?Math.floor((now-Date.parse(last_success.started_at)/1000)/86400):null;
  return {...report,last_success,days_since_success:age_days};
}
