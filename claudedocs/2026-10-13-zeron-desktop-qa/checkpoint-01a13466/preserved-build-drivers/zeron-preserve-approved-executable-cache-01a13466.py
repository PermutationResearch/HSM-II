import hashlib,json,os,shutil,stat,sys,time
from pathlib import Path
plan_path=Path(sys.argv[1]);dest=Path(sys.argv[2]);receipt=Path(sys.argv[3])
plan=json.loads(plan_path.read_text());root=Path(plan['root'])
assert root.is_dir() and root.resolve()==root
assert dest.parent==Path('/Volumes/HSMAuditBuildCache') and dest.name.startswith('zeron-approved-')
assert dest.parent.is_dir() and not dest.parent.is_symlink()
dest.mkdir(mode=0o700,exist_ok=True)
assert dest.lstat().st_uid==os.getuid() and stat.S_IMODE(dest.lstat().st_mode)==0o700
assert os.statvfs(dest).f_bavail*os.statvfs(dest).f_frsize>2*1024**3
report={'status':'in_progress','explicit_user_authorization':'Allow this repair build cache on LaCie','root':str(root),'destination':str(dest),'credentials_or_history_transferred':False,'available_before':os.statvfs(root).f_bavail*os.statvfs(root).f_frsize,'entries':[]}
def digest(p):
 h=hashlib.sha256()
 with p.open('rb') as f:
  for block in iter(lambda:f.read(4*1024*1024),b''):h.update(block)
 return h.hexdigest()
def save():
 report['available_latest']=os.statvfs(root).f_bavail*os.statvfs(root).f_frsize
 receipt.write_text(json.dumps(report,indent=2)+'\n')
for row in sorted(plan['files'],key=lambda r:r['physical'],reverse=True):
 p=Path(row['path']);relative=p.relative_to(root);s=p.lstat()
 assert stat.S_ISREG(s.st_mode) and s.st_mode&0o111 and s.st_uid==os.getuid() and s.st_nlink==1
 assert (s.st_size,s.st_mtime_ns,stat.S_IMODE(s.st_mode))==(row['logical'],row['mtime_ns'],row['mode'])
 assert p.parent==root/'deps' or root/'build' in p.parents
 sha=digest(p);target=dest/relative;target.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
 assert not target.is_symlink()
 if not target.exists():shutil.copy2(p,target)
 t=target.lstat()
 assert stat.S_ISREG(t.st_mode) and t.st_uid==s.st_uid and t.st_size==s.st_size and t.st_mtime_ns==s.st_mtime_ns and stat.S_IMODE(t.st_mode)==stat.S_IMODE(s.st_mode) and digest(target)==sha
 now=p.lstat();assert (now.st_ino,now.st_size,now.st_mtime_ns)==(s.st_ino,s.st_size,s.st_mtime_ns) and digest(p)==sha
 link=p.with_name('.zeron-preserved-'+p.name);assert not link.exists() and not link.is_symlink();link.symlink_to(target);os.replace(link,p)
 assert p.is_symlink() and p.resolve()==target and digest(p)==sha
 report['entries'].append({**row,'sha256':sha,'destination':str(target),'bytes_owner_mode_mtime_preserved':True})
 if len(report['entries'])%100==0:save();print(json.dumps({'completed':len(report['entries']),'available':report['available_latest']}),flush=True)
report.update(status='complete',count=len(report['entries']),physical_before=sum(r['physical'] for r in report['entries']));save()
print(json.dumps({k:report[k] for k in ('status','count','physical_before','available_before','available_latest')}),flush=True)
