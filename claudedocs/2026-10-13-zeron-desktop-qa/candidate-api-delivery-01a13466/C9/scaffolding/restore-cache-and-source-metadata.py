#!/usr/bin/env python3
"""Parent-released metadata only: restore exact target and unchanged timestamps."""
import hashlib,json,os,stat,subprocess
from pathlib import Path
OWNED=Path(__file__).resolve().parent
OUT=Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5')
OLD=OUT.with_name(OUT.name+'.superseded-C7-586a7c7c')/'checkout'
NEW=OUT/'checkout'
TREE='b108ff48856cdc253a8b63774a7cf7fbe08f905b'
oldcache=OLD/'target/company-os-commands';newcache=NEW/'target/company-os-commands'
assert subprocess.check_output(['git','write-tree'],cwd=NEW,text=True).strip()==TREE
assert oldcache.is_dir() and not oldcache.is_symlink() and not newcache.exists()
s=oldcache.stat();assert s.st_ino==443363007
paths=subprocess.check_output(['git','ls-files','-z'],cwd=NEW).decode().split('\0')
def sha(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  while b:=f.read(1024*1024):h.update(b)
 return h.hexdigest()
restore=[];skip=[]
for name in filter(None,paths):
 old=OLD/name;new=NEW/name
 if not old.is_file() or not new.is_file() or old.is_symlink() or new.is_symlink():skip.append(name);continue
 a=old.stat();b=new.stat()
 if a.st_uid!=os.getuid() or b.st_uid!=os.getuid() or stat.S_IMODE(a.st_mode)!=stat.S_IMODE(b.st_mode):skip.append(name);continue
 if a.st_size!=b.st_size or sha(old)!=sha(new):skip.append(name);continue
 after=old.stat();assert (a.st_ino,a.st_size,a.st_mtime_ns)==(after.st_ino,after.st_size,after.st_mtime_ns)
 restore.append({'path':name,'sha256':sha(new),'atime_ns':a.st_atime_ns,'mtime_ns':a.st_mtime_ns,'mode':stat.S_IMODE(a.st_mode),'uid':a.st_uid})
# Journal all selected metadata before modifying any destination.
receipt={'schema':'hsm.private_candidate_C9_metadata_restore.v1','tree':TREE,'old_cache':str(oldcache),'new_cache':str(newcache),'cache_inode':s.st_ino,'cache_bytes_copied_or_modified':False,'unchanged_source_file_count':len(restore),'changed_or_incompatible_paths_preserved':skip,'source_metadata':restore,'status':'selected_before_move'}
path=OWNED/'metadata-restore-receipt.json';path.write_text(json.dumps(receipt,indent=2)+'\n')
newcache.parent.mkdir(mode=0o700,exist_ok=True);oldcache.rename(newcache)
assert newcache.stat().st_ino==s.st_ino and not newcache.is_symlink()
for row in restore:
 p=NEW/row['path'];assert sha(p)==row['sha256'];os.utime(p,ns=(row['atime_ns'],row['mtime_ns']))
 assert p.stat().st_mtime_ns==row['mtime_ns']
assert subprocess.check_output(['git','write-tree'],cwd=NEW,text=True).strip()==TREE
subprocess.run(['git','diff','--quiet'],cwd=NEW,check=True)
assert not subprocess.check_output(['git','ls-files','--others','--exclude-standard'],cwd=NEW,text=True).strip()
receipt['status']='passed';path.write_text(json.dumps(receipt,indent=2)+'\n')
print(json.dumps({k:v for k,v in receipt.items() if k!='source_metadata'},indent=2))
