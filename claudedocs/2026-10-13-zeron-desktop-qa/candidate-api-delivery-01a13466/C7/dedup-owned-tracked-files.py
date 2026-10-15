import ctypes,hashlib,json,os,stat,subprocess,time,uuid
from pathlib import Path
original=Path('/Users/cno/hyper-stigmergic-morphogenesisII')
base=Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
roots=[Path('/private/tmp/zeron-private-integration-source-01a13466'),Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout'),Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5-superseded-C5/checkout'),Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5-superseded-C6/checkout')]
expected=['586a7c7c5b53ca9ec3781624b30b68c831702a0e','586a7c7c5b53ca9ec3781624b30b68c831702a0e','4088d2c35dd054a00e21e1b7b0a96f7e015f5b17','7620e8469fc9065148b8fd8d8dab3a0601d2383a']
def git(root,*args):return subprocess.check_output(['git',*args],cwd=root)
def available():s=os.statvfs('/private/tmp');return s.f_bavail*s.f_frsize
def digest(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  while b:=f.read(4*1024*1024):h.update(b)
 return h.hexdigest()
def identity(s):return(s.st_dev,s.st_ino,s.st_size,s.st_mtime_ns,s.st_uid,stat.S_IMODE(s.st_mode))
lib=ctypes.CDLL('/usr/lib/libSystem.B.dylib',use_errno=True);lib.clonefile.argtypes=[ctypes.c_char_p,ctypes.c_char_p,ctypes.c_int];lib.clonefile.restype=ctypes.c_int
root_dirty=set(git(original,'diff','--name-only','-z').decode().split('\0'))|set(git(original,'diff','--cached','--name-only','-z').decode().split('\0'))
receipt={'schema':'hsm.owned_tracked_local_cow_dedup.v1','status':'running','original_source_read_only':str(original),'available_before_bytes':available(),'roots':[],'external_transfer':False,'source_content_changed':False}
p=base/'owned-tracked-local-COW-dedup.json'
for root,want in zip(roots,expected):
 assert git(root,'write-tree').decode().strip()==want
 before_diff=git(root,'diff','--name-only','-z');assert before_diff==b''
 before_untracked=git(root,'ls-files','--others','--exclude-standard','-z')
 result={'root':str(root),'tree':want,'entries':[],'skipped':[]}
 for entry in git(root,'ls-files','--stage','-z').decode().split('\0'):
  if not entry:continue
  head,rel=entry.split('\t',1);mode=head.split()[0]
  if mode not in ['100644','100755'] or rel in root_dirty:continue
  src=original/rel;dst=root/rel
  if not src.exists() or src.is_symlink() or not dst.exists() or dst.is_symlink():continue
  a=src.lstat();b=dst.lstat()
  if not stat.S_ISREG(a.st_mode) or not stat.S_ISREG(b.st_mode) or a.st_uid!=os.getuid() or b.st_uid!=os.getuid() or a.st_size!=b.st_size:continue
  h=digest(dst)
  if digest(src)!=h:continue
  temp=dst.with_name('.zeron-local-tracked-cow-'+uuid.uuid4().hex)
  if lib.clonefile(os.fsencode(src),os.fsencode(temp),0):raise OSError(ctypes.get_errno(),'clonefile without fallback',str(src))
  try:
   if identity(src.stat())!=identity(a) or digest(src)!=h or digest(temp)!=h or identity(dst.stat())!=identity(b):
    result['skipped'].append({'path':rel,'reason':'source_or_destination_race'});continue
   os.chmod(temp,stat.S_IMODE(b.st_mode));os.utime(temp,ns=(b.st_atime_ns,b.st_mtime_ns))
   st=temp.stat();assert st.st_uid==b.st_uid and st.st_mtime_ns==b.st_mtime_ns and stat.S_IMODE(st.st_mode)==stat.S_IMODE(b.st_mode)
   os.replace(temp,dst)
   result['entries'].append({'path':rel,'sha256':h,'bytes':b.st_size,'destination_uid':b.st_uid,'destination_mode':stat.S_IMODE(b.st_mode),'destination_mtime_ns':b.st_mtime_ns})
  finally:
   if temp.exists():temp.unlink()
 assert git(root,'write-tree').decode().strip()==want
 assert git(root,'diff','--name-only','-z')==before_diff
 assert git(root,'ls-files','--others','--exclude-standard','-z')==before_untracked
 result['cloned_files']=len(result['entries']);result['logical_bytes']=sum(r['bytes'] for r in result['entries']);result['git_state_preserved']=True
 receipt['roots'].append(result);p.write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps({k:v for k,v in result.items() if k not in ['entries','skipped']}),flush=True)
receipt.update(status='complete',available_after_bytes=available());receipt['observed_available_delta_bytes']=receipt['available_after_bytes']-receipt['available_before_bytes'];receipt['observed_delta_not_exclusive_causality']='Parent public-cache transfer was concurrent; report observed availability only, no exclusive reclaim claim.'
p.write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps({'status':'complete','available_before':receipt['available_before_bytes'],'available_after':receipt['available_after_bytes'],'concurrent_parent_cache_work':True}),flush=True)
