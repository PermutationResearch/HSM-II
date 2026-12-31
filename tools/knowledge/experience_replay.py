"""Disposable replay. Human CLI confirmations are simulated only inside a temporary profile."""
import json
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from experience_fixture import fixture, sign

here = Path(__file__).resolve().parent


def confirm(argv, env, root, confirmation=None):
    master, slave = pty.openpty()
    child = subprocess.Popen(argv, cwd=root, env=env, stdin=slave, stdout=slave, stderr=slave)
    os.close(slave)
    output = b''
    try:
        while b'to confirm > ' not in output:
            if not select.select([master], [], [], 5)[0]:
                raise RuntimeError('confirmation not displayed')
            output += os.read(master, 8192)
        words = argv[-4:-2] if argv[-4]=='approve' else argv[-2:]
        os.write(master, ((confirmation or ' '.join(words))+'\n').encode())
        assert child.wait(timeout=5) == 0
    finally:
        os.close(master)
        if child.poll() is None:
            child.kill()


def tasks():
    values = ['sum(prices)', 'subtotal', 'cost', 'total', 'price', 'cart.total', 'sum(lines)', 'amount', 'base', 'gross']
    for i, expression in enumerate(values):
        for family, variable, goal, request in (
            ('percent', 'discount', 'discount / 100', 'Correct checkout math for the project discount convention.'),
            ('fraction', 'ratio', 'ratio', 'Keep the discount ratio fractional. Leave correct code unchanged.'),
            ('unrelated', 'cost', 'cost', 'Rename variable cost to fee only on the right side.')):
            prefix = 'return ' if i % 2 else 'net = '
            if family == 'unrelated':
                yield dict(family=family,request=request,input=f'charge{i} = cost + {i}',expected=f'charge{i} = fee + {i}')
            else:
                yield dict(family=family,request=request,input=f'{prefix}{expression} * (1 - {variable})',
                           expected=f'{prefix}{expression} * (1 - {goal})',fixture=family)


def replay(root, model, log=None, mode='matched'):
    env = dict(os.environ, HOME=str(root), AGENT_CONFIG=str(root/'config'))
    helper, secret = fixture(root,here/'experience.py')
    cli = [sys.executable,'-IB',str(helper)]
    def invoke(*args, data=None):
        return json.loads(subprocess.check_output(cli+list(args),env=env,cwd=root,input=json.dumps(data or {}).encode()))
    def tool(d, actor='author'):
        return invoke('agent',env['AGENT_CONFIG'],str(root),str(root/actor),'tool',data=d)
    if log is None:
        log = root/'observed'
        log.write_text('{"check":"fixture","exit":1}\n')
    invoke('agent',env['AGENT_CONFIG'],str(root),str(log),'observe')
    observed = tool({'action':'list'})
    failure = next(f for f in observed['failures'] if f['tool']=='check')
    proposal = dict(action='propose', name='percent', evidence=[failure['evidence']],
                    lesson='Only checkout lines containing (1 - discount) use percentage points. Replace (1 - discount) with (1 - discount / 100). Never change ratio or unrelated lines.',
                    steps=[dict(op='replace',old='(1 - discount)',new='(1 - discount / 100)')],
                    tests=[dict(input='due = x * (1 - discount)',expected='due = x * (1 - discount / 100)')])
    v = tool(proposal)['version']
    held = root/'held.json'
    held.write_text(json.dumps([dict(input='line_total = p * (1 - discount)',expected='line_total = p * (1 - discount / 100)')]))
    review = invoke('review',v,str(held))
    assert review['passed']==1
    challenge=subprocess.check_output(cli+['challenge',v],env=env,cwd=root)
    sig=root/'signed'
    sig.write_text(sign(secret,challenge)['signature'])
    confirm(cli+['approve',v,'test-reviewer',str(sig)],env,root)
    adoption = tool(dict(action='use',version=v,input='result = n * (1 - discount)'), 'other-session')
    assert adoption['output']=='result = n * (1 - discount / 100)'
    path = root/'tasks.json'
    path.write_text(json.dumps(list(tasks())))
    result = invoke('bench',str(path),model,mode)
    confirm(cli+['rollback',v],env,root)
    assert not tool(dict(action='list'))['active']
    history=invoke('history',v)
    assert history[0]['event']=='rollback'
    return dict(scope='disposable project, scripted approvals, synthetic paired inputs',
                evidence='historical check log' if log != root/'observed' else 'fixture',
                review=review,events=[x['event'] for x in reversed(history)],**result)


if __name__=='__main__':
    with tempfile.TemporaryDirectory() as d:
        print(json.dumps(replay(Path(d),sys.argv[1],Path(sys.argv[2]) if len(sys.argv)>2 else None,sys.argv[3] if len(sys.argv)>3 else 'matched'),indent=2))
