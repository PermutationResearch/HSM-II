import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

test('Python worker uses metadata from the same history response, without an extra metadata fetch',()=>{
  const dir=mkdtempSync(join(tmpdir(),'yfinance-protocol-'));
  try{
    writeFileSync(join(dir,'yfinance.py'),`import types\n\ndef set_tz_cache_location(path): pass\nclass Stamp:\n def timestamp(self): return 1700000000\nclass Frame:\n empty=False\n def iterrows(self): return iter([(Stamp(), {'Open':10,'High':12,'Low':9,'Close':11,'Adj Close':10.5,'Volume':100})])\nclass Ticker:\n def __init__(self, symbol): self._price_history=types.SimpleNamespace(_history_metadata={'currency':'USD','regularMarketPrice':11,'regularMarketTime':1700000000})\n def history(self, **kwargs):\n  assert kwargs['auto_adjust'] is False\n  assert kwargs['timeout']==10\n  return Frame()\n def get_history_metadata(self): raise RuntimeError('Extra metadata network call is forbidden')\n`);
    const dist=join(dir,'yfinance-0.2.65.dist-info');execFileSync('mkdir',['-p',dist]);writeFileSync(join(dist,'METADATA'),'Metadata-Version: 2.1\nName: yfinance\nVersion: 0.2.65\n');
    const request={id:1,args:{symbols:['SPY'],start:'2026-01-01',end:'2026-11-17',interval:'1d'}};
    const output=execFileSync('python3',['-B',fileURLToPath(new URL('../research/yfinance-worker.py',import.meta.url)),dir],{input:JSON.stringify(request)+'\n',encoding:'utf8',env:{...process.env,PYTHONPATH:dir,PYTHONDONTWRITEBYTECODE:'1'}});
    const r=JSON.parse(output);assert.equal(r.id,1);assert.deepEqual(r.result.errors,[]);assert.equal(r.result.library_version,'0.2.65');assert.equal(r.result.rows[0].currency,'USD');assert.equal(r.result.rows[0].source_as_of,1700000000);assert.equal(r.result.rows[0].rows[0].adj_close,10.5);assert.equal(r.result.rows[0].rows[0].close,11);
  }finally{rmSync(dir,{recursive:true,force:true})}
});
