from pathlib import Path
import hashlib,shutil,os,json,stat,time
source=Path('/Users/cno/hyper-stigmergic-morphogenesisII/target/company-os-commands/debug/deps')
destination=Path('/Volumes/HSMAuditBuildCache/zeron-candidate-cache-01a13466/deps')
assert source.is_dir() and not source.is_symlink()
assert not destination.exists()
destination.mkdir(parents=True)
receipt=[]

def digest(p):
    h=hashlib.sha256()
    with p.open('rb') as f:
        while b:=f.read(4*1024*1024):h.update(b)
    return h.hexdigest()

def copy_verified(src,dst):
    before=src.lstat()
    if stat.S_ISLNK(before.st_mode):
        target=os.readlink(src)
        dst.symlink_to(target)
        receipt.append({'source':str(src),'symlink':target})
    elif stat.S_ISDIR(before.st_mode):
        dst.mkdir()
        for item in src.iterdir():copy_verified(item,dst/item.name)
    else:
        assert stat.S_ISREG(before.st_mode)
        shutil.copy2(src,dst)
        checksum=digest(src)
        assert checksum==digest(dst),str(src)
        after=src.lstat()
        assert (before.st_ino,before.st_size,before.st_mtime_ns)==(after.st_ino,after.st_size,after.st_mtime_ns),str(src)
        receipt.append({'source':str(src),'bytes':before.st_size,'sha256':checksum})
    if len(receipt)%100==0:print(json.dumps({'verified_entries':len(receipt)}),flush=True)

for item in source.iterdir():copy_verified(item,destination/item.name)
manifest=destination.parent/'deps-relocation-manifest.json'
manifest.write_text(json.dumps({'source':str(source),'destination':str(destination),'files':receipt},indent=2)+'\n')
old=source.with_name('deps-relocation-source-01a13466')
assert not old.exists()
source.rename(old)
source.symlink_to(destination,target_is_directory=True)
assert source.resolve()==destination
shutil.rmtree(old)
print(json.dumps({'cache_relocated':str(source),'verified_entries':len(receipt)}),flush=True)
archives=Path('/private/tmp/zeron-repair-01a13466-preserved-builds')
archive_destination=destination.parent/'preserved-builds'
archive_destination.mkdir()
for src in archives.glob('*.gz'):
    assert not src.is_symlink()
    dst=archive_destination/src.name
    checksum=digest(src)
    shutil.copy2(src,dst)
    assert checksum==digest(dst)==digest(src)
    src.unlink()
    src.symlink_to(dst)
    print(json.dumps({'archive_relocated':str(src),'bytes':dst.stat().st_size,'compressed_sha256':checksum}),flush=True)
print('OWNED_CACHE_RELOCATION_COMPLETE',flush=True)
