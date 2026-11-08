import assert from 'node:assert/strict';
import {mkdtempSync,rmSync,writeFileSync,readFileSync,existsSync} from 'node:fs';
import {join} from 'node:path';import {tmpdir} from 'node:os';import {DatabaseSync} from 'node:sqlite';
import {backupResearchStores} from '../research/backup.mjs';
const root=mkdtempSync(join(tmpdir(),'research-backup-'));
try{const dbPath=join(root,'live.sqlite'),db=new DatabaseSync(dbPath);db.exec('PRAGMA journal_mode=WAL; CREATE TABLE records(value TEXT); INSERT INTO records VALUES (\'known\')');const ledger=join(root,'ledger.json');writeFileSync(ledger,'{"decisions":[]}');
 const options={output:join(root,'snapshot'),sources:{journal:dbPath,ledger},freeBytes:()=>1e12,minFree:1};
 const report=await backupResearchStores(options);assert.equal(report.complete,true);assert.equal(report.stores.length,2);
 const copy=new DatabaseSync(join(options.output,'journal.sqlite'),{readOnly:true});assert.equal(copy.prepare('select value from records').get().value,'known');copy.close();assert.deepEqual(JSON.parse(readFileSync(join(options.output,'ledger.json'))),{decisions:[]});
 await assert.rejects(()=>backupResearchStores(options),/exists/,'never overwrite an existing backup');
 const low=join(root,'low');await assert.rejects(()=>backupResearchStores({...options,output:low,freeBytes:()=>0}),/free space/);assert.equal(existsSync(low),false);db.close();console.log('research backup: WAL-consistent snapshots, verification, overwrite and disk guards passed');
}finally{rmSync(root,{recursive:true,force:true});}
