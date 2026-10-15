import os, json, stat, hashlib, shutil, subprocess, time
from pathlib import Path
S=Path('/private/tmp/zeron-repair-01a13466-app')
D=Path('/Volumes/HSMAuditBuildCache/zeron-native-target-01a13466')
B=Path('/private/tmp/zeron-repair-01a13466-app-verified-relocation-backup')
R=Path('/private/tmp/zeron-native-target-relocation-01a13466');R.mkdir(exist_ok=True,mode=0o700)
def sha(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  for b in iter(lambda:f.read(4*1024*1024),b''):h.update(b)
 return h.hexdigest()
def snap(root):
 rows=[]
 for base,dirs,files in os.walk(root,followlinks=False):
  for n in dirs+files:
   p=Path(base)/n;s=p.lstat();row={'path':str(p.relative_to(root)),'uid':s.st_uid,'gid':s.st_gid,'mode':stat.S_IMODE(s.st_mode),'mtime_ns':s.st_mtime_ns}
   assert s.st_uid==os.getuid(),('not owned',str(p))
   if stat.S_ISLNK(s.st_mode):row.update(kind='link',target=os.readlink(p))
   elif stat.S_ISDIR(s.st_mode):row.update(kind='directory')
   elif stat.S_ISREG(s.st_mode):row.update(kind='file',bytes=s.st_size,sha256=sha(p))
   else:raise RuntimeError('unexpected special file '+str(p))
   rows.append(row)
 return sorted(rows,key=lambda r:r['path'])
def no_compiler():
 lines=subprocess.check_output(['/bin/ps','-axo','pid,command'],text=True).splitlines()
 blocked=[s for s in lines if ('/bin/rustc ' in s or ('cargo ' in s and (' build ' in s or ' test ' in s))) and 'zeron-relocate' not in s]
 assert not blocked,('compiler active',blocked)
assert S.is_dir() and not S.is_symlink() and not D.exists() and not B.exists()
assert D.parent.is_mount() and D.parent.stat().st_uid==os.getuid()
assert json.loads(Path('/private/tmp/zeron-final-desktop-build-01a13466/release.json').read_text())['allowed'] is False
no_compiler();before=snap(S);(R/'source-manifest.json').write_text(json.dumps(before,indent=2)+'\n')
print(json.dumps({'status':'copying','regular_files':sum(r['kind']=='file' for r in before),'bytes':sum(r.get('bytes',0) for r in before)}),flush=True)
shutil.copytree(S,D,symlinks=True,copy_function=shutil.copy2)
os.chmod(D,0o700)
after=snap(D);assert before==after,'copy hash or metadata mismatch';assert snap(S)==before,'source changed';no_compiler()
(R/'copy-verified.json').write_text(json.dumps({'verified':True,'manifest_sha256':sha(R/'source-manifest.json'),'destination':str(D)})+'\n')
S.rename(B)
try:
 S.symlink_to(D,target_is_directory=True)
 assert S.resolve()==D and snap(S)==before and snap(B)==before
except BaseException:
 if S.is_symlink():S.unlink()
 B.rename(S)
 raise
# Remove only the complete, exact verified original generated target copy.
shutil.rmtree(B)
f=os.statvfs('/private/tmp');e=os.statvfs(D)
receipt={'complete':True,'original_path':str(S),'external_target':str(D),'original_is_symlink':S.is_symlink(),'manifest_sha256':sha(R/'source-manifest.json'),'regular_files':sum(r['kind']=='file' for r in before),'regular_bytes':sum(r.get('bytes',0) for r in before),'internal_free_bytes':f.f_bavail*f.f_frsize,'external_free_bytes':e.f_bavail*e.f_frsize,'source_after_link_verified':True}
(R/'receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt),flush=True)
