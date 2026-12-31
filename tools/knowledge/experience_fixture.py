"""Isolated test reviewer. Never used or installed by the production CLI."""
import subprocess


def reviewer(root):
    secret = root/'fixture'
    policy = root/'reviewers'
    subprocess.run(['/usr/bin/ssh-keygen','-q','-t','ed25519','-N','','-f',str(secret)],check=True)
    policy.write_text('test-reviewer namespaces="blood-experience-v1" '+secret.with_suffix('.pub').read_text())
    return secret, policy


def sign(secret, data):
    r = subprocess.run(['/usr/bin/ssh-keygen','-Y','sign','-n','blood-experience-v1','-f',str(secret)],
                       input=data,check=True,capture_output=True)
    return dict(reviewer='test-reviewer',signature=r.stdout.decode())


def fixture(root, helper):
    """Replace only the trust anchor inside a new disposable profile."""
    secret,policy=reviewer(root)
    mount=root/'.local/bin/.blood-knowledge'
    mount.mkdir(parents=True,exist_ok=True)
    wrapper=mount/'experience.py'
    assert not wrapper.exists()
    wrapper.write_text('''import importlib.util, sys, os
from pathlib import Path
assert Path.home().resolve()==Path(%r).resolve()
assert Path(os.environ['AGENT_CONFIG']).resolve()==Path.home().resolve()/'config'
spec=importlib.util.spec_from_file_location("governance",%r)
module=importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.verify_signature=lambda packet,proof: module.verify_packet(Path(%r),packet,proof)
try:
    result=module.run(sys.argv[1:])
    if result is not None: print(module.encode(result))
except Exception as exc:
    sys.exit(str(exc))
'''%(str(root),str(helper.resolve()),str(policy)))
    return wrapper,secret
