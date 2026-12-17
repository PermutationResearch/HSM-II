import subprocess,os,time,signal,pathlib,json
repo=pathlib.Path('/Users/cno/hyper-stigmergic-morphogenesisII')
candidate=pathlib.Path('/private/tmp/zeron-private-integration-candidate-01a13466-C2/checkout')
target=pathlib.Path('/private/tmp/zeron-candidate-api-target-01a13466')
expected='cade1450f3d228361008ae89bb129d0ae60c3a7f'
assert subprocess.check_output(['git','write-tree'],cwd=candidate,text=True).strip()==expected
link=target/'debug/deps/libhyper_stigmergy-c3e1da5d2137738b.rlib'
if link.is_symlink():
    assert str(link.resolve()).startswith('/Volumes/HSMAuditBuildCache/zeron-repair-01a13466-artifacts/')
    link.unlink()
env=os.environ.copy()
env.update(CARGO_TARGET_DIR=str(target),CARGO_PROFILE_DEV_DEBUG='0',CARGO_INCREMENTAL='0',CARGO_BUILD_JOBS='1',RUSTC_WRAPPER='',RUSTC_WORKSPACE_WRAPPER='')
log=candidate.parent/'server-build.log'
started=time.monotonic()
with log.open('wb') as output:
    child=subprocess.Popen(['cargo','+1.97.0','build','--locked','--offline','--bin','hsm_console'],cwd=candidate,env=env,stdout=output,stderr=subprocess.STDOUT,start_new_session=True)
    print(json.dumps({'pid':child.pid,'log':str(log),'candidate_tree':expected}),flush=True)
    abort=None
    while child.poll() is None:
        available=os.statvfs('/private/tmp').f_bavail*os.statvfs('/private/tmp').f_frsize
        if available<500*1024*1024 or time.monotonic()-started>2700:
            abort='disk floor' if available<500*1024*1024 else 'owned build timeout'
            os.killpg(child.pid,signal.SIGTERM)
            try: child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid,signal.SIGKILL);child.wait()
            break
        time.sleep(2)
    exit_code=child.wait()
print(json.dumps({'exit':exit_code,'abort':abort,'elapsed_seconds':round(time.monotonic()-started)}),flush=True)
print('\n'.join(log.read_text(errors='replace').splitlines()[-18:]),flush=True)
assert subprocess.check_output(['git','write-tree'],cwd=candidate,text=True).strip()==expected
raise SystemExit(exit_code if exit_code else (75 if abort else 0))
