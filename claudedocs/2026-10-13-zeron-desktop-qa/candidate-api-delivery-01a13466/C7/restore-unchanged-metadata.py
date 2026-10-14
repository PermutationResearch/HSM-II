import hashlib,json,os,stat,subprocess
from pathlib import Path
root=Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
base=Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
expected='586a7c7c5b53ca9ec3781624b30b68c831702a0e'
def tree():
 return subprocess.check_output(['git','write-tree'],cwd=root,text=True).strip()
assert tree()==expected
snapshot=json.loads((base/'C6-tracked-mtime-snapshot.json').read_text())
restored=[]; skipped=[]
for row in snapshot['rows']:
 p=root/row['path']
 if not p.is_file() or p.is_symlink():
  skipped.append({'path':row['path'],'reason':'not_regular'}); continue
 st=p.stat(); digest=hashlib.sha256(p.read_bytes()).hexdigest()
 if digest!=row['sha256'] or stat.S_IMODE(st.st_mode)!=row['mode']:
  skipped.append({'path':row['path'],'reason':'changed_content_or_mode'}); continue
 os.utime(p,ns=(row['atime_ns'],row['mtime_ns']),follow_symlinks=False)
 after=p.stat()
 assert after.st_mtime_ns==row['mtime_ns'] and stat.S_IMODE(after.st_mode)==row['mode']
 restored.append(row['path'])
assert tree()==expected
assert subprocess.check_output(['git','diff','--name-only'],cwd=root,text=True)==''
receipt={'schema':'hsm.frozen_candidate_metadata_restore.v1','status':'passed','tree':expected,'restored_count':len(restored),'skipped':skipped,'restored_paths':restored,'policy':'Restore timestamps only for regular files with identical SHA256 and mode; preserve all changed and new C7 content and metadata.'}
(base/'C7-unchanged-metadata-restoration.json').write_text(json.dumps(receipt,indent=2)+'\n')
print(json.dumps({'status':'passed','restored':len(restored),'skipped':skipped}))
