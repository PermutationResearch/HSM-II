import hashlib,json,os,shutil,stat
from pathlib import Path
base=Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
final=Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout/target/company-os-commands')
paths=[Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5-superseded-C5/checkout/target/company-os-commands'),Path('/private/tmp/zeron-candidate-api-target-01a13466')]
assert final.is_dir() and not final.is_symlink()
prior=json.loads((base/'obsolete-C5-cache-comparison.json').read_text())
assert prior['status']=='matched' and prior['files']==4287
manifest=[]
def digest(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  while b:=f.read(4*1024*1024):h.update(b)
 return h.hexdigest()
for root in paths:
 assert root.resolve()==root and root.is_dir() and root.stat().st_uid==os.getuid()
 assert {p.name for p in root.iterdir()}=={'CACHEDIR.TAG','tmp','debug'}
 rows=[]
 for p in sorted(root.rglob('*')):
  st=p.lstat()
  assert not stat.S_ISLNK(st.st_mode)
  assert st.st_uid==os.getuid()
  if stat.S_ISDIR(st.st_mode):continue
  assert stat.S_ISREG(st.st_mode)
  rows.append({'path':str(p.relative_to(root)),'sha256':digest(p),'bytes':st.st_size,'mode':stat.S_IMODE(st.st_mode),'mtime_ns':st.st_mtime_ns,'inode':st.st_ino})
 assert len(rows)==4287
 manifest.append({'root':str(root),'files':rows,'logical_bytes':sum(r['bytes'] for r in rows),'top_entries':['CACHEDIR.TAG','debug','tmp']})
a={r['path']:(r['sha256'],r['bytes'],r['mode']) for r in manifest[0]['files']};b={r['path']:(r['sha256'],r['bytes'],r['mode']) for r in manifest[1]['files']};assert a==b
receipt={'schema':'hsm.owned_redundant_cache_cleanup.v1','status':'manifest_verified_before_removal','authorization':'Parent explicit task-generated redundant cache clone cleanup; final literal cache/source/history/receipts preserved','manifests':manifest,'final_cache_preserved':str(final),'active_compiler_check':'Parent confirmed global Rust resources idle; owned Cargo group68237 confirmed empty','external_transfer':False}
p=base/'redundant-cache-cleanup.json';p.write_text(json.dumps(receipt,indent=2)+'\n')
durable=Path('/Users/cno/hyper-stigmergic-morphogenesisII/claudedocs/2026-10-13-zeron-desktop-qa/candidate-api-delivery-01a13466/C7/redundant-cache-cleanup.json');shutil.copy2(p,durable)
for root in paths:shutil.rmtree(root)
assert final.is_dir() and not final.is_symlink()
receipt['status']='complete';receipt['removed_paths']=[str(p) for p in paths];receipt['actual_volume_reclaim_not_assumed']=True
p.write_text(json.dumps(receipt,indent=2)+'\n');shutil.copy2(p,durable)
print(json.dumps({'status':'complete','removed_paths':receipt['removed_paths'],'files_per_clone':4287,'final_cache_preserved':str(final)}))
