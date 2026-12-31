"""Installed MCP read, controlled local model and edit test. Only touches an isolated profile."""
import json
import os
from pathlib import Path
import random
import select
import subprocess
import sys
import tempfile
import time

here = Path(__file__).resolve().parent
sys.path.insert(0,str(here))
from experience_fixture import fixture, sign
from experience_replay import confirm
from experience_holdout import tasks

decide = '--decide' in sys.argv

codec = '--codec' in sys.argv

def sign_in_fixture(argv,env,root):
    """Only the disposable fixture signing key may drive this simulated reviewer."""
    import pty
    import re
    master,slave=pty.openpty()
    proc=subprocess.Popen(argv,env=env,cwd=root,stdin=slave,stderr=slave,stdout=-1)
    os.close(slave)
    try:
        display=b''
        while b' to sign.' not in display:
            assert select.select([master],[],[],8)[0],'no challenge prompt'
            display+=os.read(master,8192)
        prompt=re.search(rb'Type (sign-(?:review|outcome) [0-9a-f]{24}) to sign\.',display)
        assert prompt
        os.write(master,prompt[1]+b'\n')
        signed=proc.communicate(timeout=10)[0]
        assert proc.returncode==0,'fixture signature failed'
        return json.loads(signed)
    finally:
        os.close(master)
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def trials():
    if codec:
        for name in ('record','entry','archive','item','snapshot'):
            old=f'{name} = decode_v1(payload)'
            new=f'{name} = decode_v2(payload)'
            yield dict(family='migration',request='Migrate this reader to the current project format.',input=old,expected=new)
            yield dict(family='current',request='Check whether this reader is up to date.',input=new,expected=new)
            yield dict(family='pinned',request='This legacy reader must stay on v1. Do not edit it.',input=old,expected=old)
        return
    yield from tasks()
    if decide:
        for term in ['subtotal','net','price','hours * rate','base']:
            original=f'due = ({term}) * (1 - discount)'
            yield dict(family='conflicting',request='For this file discount is a fraction. Leave the line unchanged.',
                       input=original,expected=original)

agent = Path(os.environ.get('AGENT_BIN',Path.home()/'.local/bin/blood-agent'))
helper = Path(os.environ.get('EXPERIENCE_HELPER',here/'experience.py'))
with tempfile.TemporaryDirectory() as d:
    root = Path(d).resolve()
    project = root/'project'
    project.mkdir()
    subprocess.run(['git','init','-q'],cwd=project,check=True)
    env = dict(HOME=str(root), AGENT_CONFIG=str(root/'config'), AGENT_STATE=str(root/'state'),
               PATH=os.environ['PATH'],CODE_INDEX_DB=str(root/'index.sqlite'))
    wrapper,secret = fixture(root,helper)
    cli = [sys.executable,'-IB',str(wrapper)]
    (root/'config').mkdir()
    (root/'config/config.json').write_text('{}')
    def start(name, off=False):
        desk=root/name
        (desk/'tmp').mkdir(parents=True)
        return subprocess.Popen([agent,'tools','--root',project,'--scratch',desk/'tmp','--log',desk/'log.jsonl'],
                                env=dict(env,BLOOD_EXPERIENCE_CONTEXT='off' if off else 'on'),text=True,stdin=-1,stdout=-1)
    def tool(proc,tool_name,bad=False,**args):
        data=dict(id=1,method='tools/call',params=dict(name=tool_name,arguments=args))
        proc.stdin.write(json.dumps(data)+'\n')
        proc.stdin.flush()
        assert select.select([proc.stdout],[],[],20)[0]
        response=json.loads(proc.stdout.readline())['result']
        message=response['content'][0]['text']
        assert response['isError']==bad,message[:250]
        if not bad:
            return json.loads(message) if tool_name in ("experience","repair") else message

    def human(*args):
        return json.loads(subprocess.check_output(cli+list(args),cwd=project,env=env))
    def report(*args):
        print(*args,file=sys.stderr,flush=True)
    producer,consumer,baseline=start('a'),start('b'),start('control',True)
    model=None
    try:
        log=root/'check.jsonl'
        log.write_text(json.dumps(dict(check='codec' if codec else 'checkout',exit=1))+'\n')
        subprocess.check_output(cli+['agent',env['AGENT_CONFIG'],project,log,'observe'],input=b'{}',env=env)
        failure=tool(producer,'experience',action='list')['failures'][0]['evidence']
        old,new,lesson=('decode_v1(payload)','decode_v2(payload)','The project now reads the v2 wire format.') if codec else (
            '(1 - discount)','(1 - discount / 100)','Discount is expressed in percentage points.')
        v=tool(producer,'experience',action='propose',name='codec' if codec else 'checkout',lesson=lesson,
               evidence=[failure],steps=[dict(op='replace',old=old,new=new)],
               tests=[dict(input='x = '+old,expected='x = '+new)])['version']
        cases=root/'cases.json'
        cases.write_text(json.dumps([dict(input='y = '+old,expected='y = '+new)]))
        assert human('review',v,str(cases))['passed']==1
        packet=subprocess.check_output(cli+['private-challenge',v],env=env,cwd=project)
        private_cases=root/'reviewer-only.json'
        private_cases.write_text(json.dumps([dict(input='z = '+old,expected='z = '+new),
             dict(input='no change',expected='no change'),dict(input=old+old,expected=old+old)]))
        challenge=root/'challenge'
        challenge.write_bytes(packet)

        sig=root/'signed'
        sig.write_text(sign(secret,packet)['signature'])
        unsigned=subprocess.run([sys.executable,'-IB',helper,'approve',v,'test-reviewer',sig],env=env,cwd=project,
                                input=b'',capture_output=True)
        assert unsigned.returncode!=0
        tool(producer,'experience',bad=True,action='approve',version=v)
        bundle=root/'review-bundle.json'
        receipt=sign_in_fixture(cli+['sign-review',challenge,private_cases,'test-reviewer',secret],env,project)
        assert receipt['packet']['review']['controls']==2
        assert 'no change' not in json.dumps(receipt)
        evaluated=root/'evaluated.json'
        evaluated.write_text(json.dumps(receipt['packet']))
        assert human('verify-challenge',str(evaluated),str(private_cases))['verified']
        bundle.write_text(json.dumps(receipt))
        confirm(cli+['approve-bundle',str(bundle)],env,project,'approve '+v)
        report('Signed test review accepted by isolated trust store. Agent approval rejected.')
        sample='data = decode_v1(payload)' if codec else 'due = price * (1 - discount)'
        expected=sample.replace(old,new)
        (project/'billing.py').write_text(sample+'\n')
        def read(proc,path):
            return tool(proc,'read',path=path)
        assert expected not in read(baseline,'billing.py')
        candidate=read(consumer,'billing.py')
        assert expected in candidate,candidate[:500]
        assert (project/'billing.py').read_text()==sample+'\n'
        report('Automatic preview on read. Original file unchanged.')
        tool(producer,'repair',bad=True,path='billing.py')
        (project/'billing.py').write_text(sample+'\n# changed\n')
        tool(consumer,'repair',bad=True,path='billing.py')
        assert (project/'billing.py').read_text()==sample+'\n# changed\n'
        (project/'billing.py').write_text(sample+'\n')
        read(consumer,'billing.py')
        adoption=tool(consumer,'repair',path='billing.py')
        assert adoption['status']=='verified'
        for text in ['rate = 0.05',sample+' + '+old]:
            (project/'control.py').write_text(text+'\n')
            read(consumer,'control.py')
            assert tool(consumer,'repair',path='control.py')['status']=='unchanged'
            assert (project/'control.py').read_text()==text+'\n'
        assert (project/'billing.py').read_text()==expected+'\n'
        assert any(e['event']=='verified' for e in human('history',v))
        report('Path-only repair verified. Cross-session, stale, ambiguous and negative controls preserved.')
        challenge.write_text(json.dumps(human('outcome-challenge',v,adoption['repair'])))
        # The external assertion actually reads the post-edit file. Its evidence is retained as a digest.
        pending=tool(producer,'experience',action='list')['followups']
        assert len(pending)==1 and pending[0]['version']==v
        evidence=root/'assertion.json'
        observed=(project/'billing.py').read_text()
        evidence.write_text(json.dumps(dict(expected=expected+'\n',actual=observed,passed=observed==expected+'\n')))
        verdict='pass' if observed==expected+'\n' else 'fail'
        proof=sign_in_fixture(cli+['sign-outcome',challenge,evidence,'test-reviewer',secret,verdict],env,project)
        bundle.write_text(json.dumps(proof))
        assert human('import-outcome',str(bundle))['assessed']=='pass'
        outcome=tool(producer,'experience',action='outcomes',version=v)
        assert human('followups',v)==[]
        assert outcome[0]['passed']==1 and outcome[0]['unassessed']==0
        assert subprocess.run(cli+['import-outcome',bundle],cwd=project,env=env,capture_output=True).returncode!=0
        report('Operator accepted a signed review bundle. Another process saw the assessment. Duplicate rejected.')
        records=[]
        if '--apple' in sys.argv:
            model=subprocess.Popen(['/usr/bin/swift',Path(os.environ.get('BLOOD_TEST_MODEL',here/'experience_model.swift'))]+(['--decide'] if decide else []),stdin=-1,stdout=-1,text=True)
            order=[i%2 for i in range(len(list(trials())))]
            random.Random(412).shuffle(order)
            for i,case in enumerate(trials()):
                filename='pair'+str(i)+'.py'
                (project/filename).write_text(case['input']+'\n')
                for arm in [order[i],1-order[i]]:
                    (project/filename).write_text(case['input']+'\n')
                    client=consumer if arm else baseline
                    text=read(client,filename)
                    prompt=json.dumps(dict(request=case['request'],read_result=text))
                    if '--structured' in sys.argv:
                        # Split the actual line-numbered read result into source and optional metadata.
                        # The transform must not see expected answers, labels or ground truth.
                        raw,sep,annotation=text.partition("\n\n[Blood reviewed procedure preview.")
                        number,tab,line=raw.rstrip("\n").partition("\t")
                        assert tab and number.isdigit() and "\n" not in line
                        preview=json.loads(annotation.split("\n",1)[1]) if sep else None
                        if preview:
                            assert preview['original']==line
                        prompt=json.dumps(dict(request=case['request'],line=line,reference=[],
                                              proposed_corrections=[preview] if preview else []))
                    if decide or '--adapter' in sys.argv:
                        script = """
                          import {pathToFileURL} from 'node:url';
                          import {readFileSync} from 'node:fs';
                          const {applyToolPolicy} = await import(pathToFileURL(process.argv[1]));
                          const read = {type:'function', function:{name:'mcp__agent_read'}};
                          const payload={tools:[read], messages:[{role:'assistant', tool_calls:[{...read,id:'read1'}]},
                            {role:'tool', tool_call_id:'read1',content:readFileSync(0,'utf8')}]};
                          process.stdout.write(applyToolPolicy(payload,process.argv[2],'auto').messages[1].content);
                        """
                        adapter=os.environ.get('BLOOD_TEST_ADAPTER',str(here/'omp/tool-policy.js'))
                        view=subprocess.check_output(['node','--input-type=module','-e',script,adapter,case['request']],input=text,text=True)
                        prompt=json.dumps(dict(request=case['request'],read_result=json.loads(view) if view!=text else view))
                    presented=bool(json.loads(view).get('proposed_corrections')) if decide else None
                    start=time.monotonic()
                    model.stdin.write(prompt+'\n')
                    model.stdin.flush()
                    assert select.select([model.stdout],[],[],30)[0]
                    response=json.loads(model.stdout.readline())
                    reply=response.get('reply','').strip()
                    choice=response.get('action')
                    status='none'
                    if decide:
                        source=json.loads(view)['line']
                        if choice=='repair':
                            if json.loads(view)['proposed_corrections']:
                                status=tool(client,'repair',path=filename)['status']
                            else:
                                status='invalid'
                        elif choice=='edit':
                            if reply and reply!=source and '\n' not in reply:
                                tool(client,'edit',path=filename,old=source,new=reply)
                                status='edited'
                            elif reply!=source:
                                status='invalid'
                        elif choice!='keep':
                            status='invalid'
                        reply=(project/filename).read_text().removesuffix('\n')
                    records.append(dict(pair=i,family=case['family'],treatment=bool(arm),choice=choice,status=status,presented=presented,
                                        changed=reply!=case['input'],
                                        preview='[Blood reviewed procedure' in text,correct=reply==case['expected'] and status!='invalid',
                                        error=response.get('error'),ms=round(1000*(time.monotonic()-start))))
        (project/'pending.py').write_text(sample+'\n')
        assert expected in read(consumer,'pending.py')
        confirm(cli+['rollback',v],env,project)
        assert tool(consumer,'repair',path='pending.py')['status']=='unchanged'
        assert (project/'pending.py').read_text()==sample+'\n'
        (project/'after.py').write_text(sample+'\n')
        assert expected not in read(consumer,'after.py')
        tool(consumer,'experience',bad=True,action='use',version=v,input=sample)
        report('Live consumer stopped previewing and rejected use after rollback.')
        summary=human('outcomes',v)
        assert summary[0]['passed']==1
        print(json.dumps(dict(outcomes=summary,scope='Temporary trust policy, real detached signatures and installed tool subprocesses. Scripted preflight.',
                              format='decision' if decide else 'adapter' if '--adapter' in sys.argv else 'structured' if '--structured' in sys.argv else 'raw',
                              model='Apple Foundation Models' if records else None,
                              budget='greedy, fresh sessions, 96 output tokens, 30s timeout, 1 read, 1 generation, up to 1 mutation request per arm. Repair performs internal validation reads.',
                              baseline=sum(r['correct'] for r in records if not r['treatment']),
                              treatment=sum(r['correct'] for r in records if r['treatment']),
                              events=[r['event'] for r in reversed(human('history',v))], records=records),indent=2))
    finally:
        for p in [producer,consumer,baseline,model]:
            if p:
                p.stdin.close()
                p.wait(timeout=10)
