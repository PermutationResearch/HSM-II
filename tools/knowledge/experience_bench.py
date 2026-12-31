"""Paired local capability experiment. No changes to the active registry."""
import hashlib
import json
import platform
import random
import re
import select
import subprocess
import time
from pathlib import Path


def bench(journal, config, root, args):
    path = Path(args[0])
    raw = path.read_bytes()
    tasks = json.loads(raw)
    model = args[1] if len(args) > 1 else 'apple'
    if model not in ('apple', 'fixture'):
        raise ValueError('supported models: apple or fixture')
    if len(tasks) < 2 or len(set(t['input'] for t in tasks)) != len(tasks):
        raise ValueError('supply distinct paired tasks')
    j = journal(config, root, 'paired-evaluator')
    with j.db:
        active = j.inventory(True)
        if not active:
            raise ValueError('no active procedures')
        for item in active:
            c = j.candidate(item['version'], True)
            if any(t['input'] == x['input'] for t in tasks for x in c['tests']):
                raise ValueError('training input in benchmark')
    mode = args[2] if len(args) > 2 else 'matched'
    if mode not in ('matched','preview','reference'):
        raise ValueError('mode must be matched, preview or reference')
    worker = None
    if model == 'apple':
        source = Path(__file__).with_name('experience_model.swift')
        worker = subprocess.Popen(['/usr/bin/swift', str(source)], text=True, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, bufsize=1)
    records = []
    orders = [i % 2 for i in range(len(tasks))]
    random.Random(412).shuffle(orders)
    try:
        for i, task in enumerate(tasks):
            for arm in [orders[i], 1-orders[i]]:
                start = time.monotonic()
                reference = active if arm else []
                suggestions = j.previews(task['input']) if arm and mode == 'preview' else []
                if arm and mode == 'matched':
                    selected = j.tool(dict(action='list',input=task['input']))
                    suggestions, reference = selected['previews'], selected['active']
                payload = json.dumps(dict(request=task['request'], line=task['input'], reference=reference,
                                          proposed_corrections=suggestions)) if mode != 'reference' else json.dumps(
                                              dict(request=task['request'], line=task['input'], reference=reference))
                if len(payload) > 8000:
                    raise ValueError('reference exceeds paired experiment context limit')
                output, error, used = '', None, None
                if worker:
                    worker.stdin.write(payload+'\n')
                    worker.stdin.flush()
                    if not select.select([worker.stdout], [], [], 30)[0]:
                        raise ValueError('paired model timeout, experiment invalid')
                    response = json.loads(worker.stdout.readline())
                    output = response.get('reply', '').strip()
                    error = response.get('error')
                else:
                    output = task['input']
                    for row in reference:
                        if row['name'] == task.get('fixture'):
                            output = 'USE '+row['version']
                match = re.fullmatch(r'USE ([0-9a-f]{24})', output)
                if match:
                    used = match[1]
                    try:
                        with j.db:
                            if not any(r['version'] == used for r in reference):
                                raise ValueError('not offered')
                            output = j.tool(dict(action='use', version=used, input=task['input']))['output']
                    except ValueError:
                        error = 'inapplicable procedure'
                records.append(dict(pair=i, family=task['family'], treatment=bool(arm), previews=len(suggestions), correct=not error and
                                    output == task['expected'], used=used, error=error,
                                    latency_ms=round((time.monotonic()-start)*1000), input_bytes=len(payload.encode())))
    finally:
        if worker:
            worker.stdin.close()
            worker.wait(timeout=10)
    with j.db:
        if active != j.inventory(True):
            raise ValueError('registry changed, discard experiment')
        results = dict(mode=mode,model=model, os=platform.platform(), tasks=hashlib.sha256(raw).hexdigest(),
                       runner=hashlib.sha256(Path(__file__).read_bytes() + (source.read_bytes() if worker else b"")).hexdigest(),
                       versions=[v['version'] for v in active], pairs=len(tasks), records=records,
                       budget=dict(max_output_tokens=96, temperature='greedy', timeout_seconds=30,
                                   model_calls=1, procedure_calls=1) if worker else {'model_calls':0},
                       baseline=sum(r['correct'] for r in records if not r['treatment']),
                       treatment=sum(r['correct'] for r in records if r['treatment']))
        for version in results['versions']:
            j.record('benchmark',version,{k:v for k,v in results.items() if k != 'records'})
    return results
