"""Window-scoped scheduling. A prompt is queued for review, never injected."""
import datetime as dt
import hashlib
import json
import os
import re
import subprocess
import time


def require(ok, message):
    if not ok:
        raise ValueError(message)


def duration(value):
    m = re.fullmatch(r'(\d{1,6})([smhd])', value)
    require(m and int(m[1]), 'expected a positive duration')
    return int(m[1]) * dict(s=1, m=60, h=3600, d=86400)[m[2]]


def due(when, now, prompt=False):
    mode, _, arg = when.partition(' ')
    if mode in ('in', 'every'):
        span = duration(arg)
        if mode == 'every':
            require(span >= (300 if prompt else 60), 'when interval too short')
        return now + span
    today = dt.datetime.fromtimestamp(now).date()
    if mode == 'at' and ' ' in arg:
        t = dt.datetime.strptime(arg, '%Y-%m-%d %H:%M').timestamp()
        require(t > now, 'when is in the past')
        return t
    clock = dt.datetime.strptime(arg, '%H:%M').time()
    days = 'mon tue wed thu fri sat sun'.split()
    mask = days if mode in ('daily', 'at') else days[:5] if mode == 'weekdays' else mode.split(',')
    require(all(x in days for x in mask), 'invalid when')
    for n in range(8):
        date = today + dt.timedelta(days=n)
        t = dt.datetime.combine(date, clock).timestamp()
        if t > now and days[date.weekday()] in mask:
            return t
    raise ValueError('invalid when')


def iso(t):
    return dt.datetime.fromtimestamp(t, dt.timezone.utc).isoformat(timespec='seconds')


class Scheduler:
    def __init__(self, directory, window, check, ctl, alert, owner="", local=None):
        directory.mkdir(parents=True, exist_ok=True, mode=0o700)
        self.path = directory / (hashlib.sha256(window.encode()).hexdigest() + '.json')
        self.owner, self.local = owner, local
        self.window, self.check, self.ctl, self.alert = window, check, ctl, alert
        saved = json.loads(self.path.read_text()) if self.path.exists() else {}
        self.tasks, self.serial = saved.get('tasks', []), saved.get('serial', 0)
        self.last_poll = 0

    def save(self):
        tmp = self.path.with_suffix('.new')
        with tmp.open('w') as f:
            os.fchmod(f.fileno(), 0o600)
            json.dump(dict(serial=self.serial, tasks=self.tasks, owner=self.owner, window=self.window), f, allow_nan=False)
        os.replace(tmp, self.path)

    def commands(self, pane):
        out = []
        for row in self.ctl('blocks', pane).splitlines():
            parts = row.split('\t')
            if len(parts) < 3:
                continue
            m = re.match(r'^(?:✓|✗ (-?\d+))', parts[1])
            if m:
                out.append(dict(ev='command_finished', line=parts[2][:2048], status=int(m[1] or 0), pane=pane))
        return out

    def action(self, action, args, now=None):
        now = time.time() if now is None else now
        if action == 'tasks':
            return [{k: v for k, v in t.items() if not k.startswith('_')} for t in self.tasks]
        if action == 'pending':
            return [dict(id=t['id'],title=t['title'],prompt=t.get('prompt'),run=r) for t in self.tasks
                    for r in t['runs'] if r['outcome']=='queued' and not r.get('acknowledged')
                    and (args['by']=='carly' or t['by']==args['by'])]
        if action == 'heartbeat':
            seconds = args['seconds']
            require(args['by']=='carly' and type(seconds) is int and (seconds==0 or 300<=seconds<=86400), 'heartbeat must be off or 300 to 86400 seconds')
            self.tasks=[t for t in self.tasks if t['id']!=0]
            if seconds:
                self.tasks.append(dict(id=0,title='Heartbeat',by='heartbeat',window=self.window,
                    when='every '+str(seconds)+'s',once=False,paused=False,prompt='Review pending tasks.',
                    _due=now+seconds,next=iso(now+seconds),runs=[],_state={}))
            self.save()
            return seconds
        spec = args.get('spec', {})
        who = args['by']
        ident = spec.get('id', args.get('id'))
        old = next((t for t in self.tasks if t['id'] == ident), None)
        if action == 'ack':
            require(old and (who == old['by'] or who=='carly'), 'task unavailable')
            for r in old['runs']:
                if r['outcome']=='queued' and r['at']==args['at']:
                    r['acknowledged']=True
                    self.save()
                    return True
            return False
        if ident is not None:
            require(type(ident) is int and ident > 0, 'invalid task id')
            if not old and action != 'schedule':
                return False
            require(old and (who == old['by'] or who == 'carly'), 'task unavailable')
        if action != 'schedule':
            require(old and action in ('pause', 'resume', 'cancel'), 'unknown task operation')
            if action == 'cancel':
                self.tasks.remove(old)
            else:
                if action == 'resume':
                    self.fire(old, {'ev': 'resume'}, now)
                old['paused'] = action == 'pause'
            self.save()
            return True
        require(old or len(self.tasks) < 50, 'task limit reached')
        require(set(spec) <= set('title when on check prompt pane once expires id delivery'.split()), 'unknown task field')
        require(spec.get('delivery','queue') in ('local','queue'), 'invalid delivery')
        if spec.get('delivery')=='local':
            require(self.local and spec.get('prompt') and who=='carly', 'local text-only turns require an explicit user schedule')
        require(isinstance(spec.get('title'), str) and 0 < len(spec['title'].strip()) <= 128, 'invalid title')
        for field in ('when', 'on', 'check', 'prompt', 'expires'):
            if field in spec:
                require(isinstance(spec[field], str) and spec[field].strip() and len(spec[field]) <= 8192, 'invalid '+field)
        require(isinstance(spec.get('once', True), bool), 'invalid once')
        require(bool(spec.get('when')) != bool(spec.get('on')), 'need exactly one of when or on')
        require(spec.get('check') or spec.get('prompt'), 'provide check or prompt')
        t = dict(spec, id=ident or self.serial+1, by=who, window=self.window, paused=False, runs=[], _state={})
        if 'when' in spec:
            when = spec['when']
            t['_due'] = due(when, now, bool(spec.get('prompt')))
            t['next'] = iso(t['_due'])
            t.setdefault('once', when.startswith(('in ', 'at ')))
            require(t['once'] or not when.startswith(('at ', 'in ')), 'use every for repeating intervals')
        else:
            require(spec['on'] == 'command_finished' and type(spec.get('pane')) is int and spec['pane'] > 0,
                    'on requires command_finished and a pane number')
            ttl = duration(spec.get('expires', '12h'))
            require(ttl <= 604800, 'expires exceeds seven days')
            t['_expires'] = now + ttl
            t['_seen'] = self.commands(t['pane'])
            t.setdefault('once', True)
        if t.get('check'):
            self.check(t['check'], dict(ev='dry_run'), {})
        if old:
            self.tasks[self.tasks.index(old)] = t
        else:
            self.serial += 1
            self.tasks.append(t)
        self.save()
        return t['id']

    def fire(self, t, ev, now):
        run = dict(at=iso(now), outcome='quiet')
        try:
            result = None if ev['ev'] == 'resume' else t.get('prompt')
            if t.get('check'):
                result, state = self.check(t['check'], ev, t['_state'])
                require(isinstance(state, dict) and len(json.dumps(state)) < 32768, 'invalid check state')
                t['_state'] = state
            if result is False:
                t['done'] = True
            elif result is not None:
                require(isinstance(result, (str, dict, list)), 'invalid check result')
                text = result if isinstance(result, str) else json.dumps(result)
                run.update(outcome='queued' if t.get('prompt') else 'said', text=text[:2048])
                if t.get('delivery')=='local':
                    run.update(outcome='said',text=self.local(t['prompt'],text)[:2048])
                try:
                    self.alert(t['title'], 'Review scheduled prompt in Blood Chat' if run['outcome']=='queued' else run['text'][:200])
                except (OSError,subprocess.SubprocessError):
                    run['notification_failed']=True
                if t['once']:
                    t['done'] = True
        except Exception as exc:
            run.update(outcome='failed', text=str(exc)[:240])
        t['runs'] = (t['runs']+[run])[-10:]

    def tick(self, now=None):
        now = time.time() if now is None else now
        poll = self.last_poll + 2 <= now
        if poll:
            self.last_poll = now
        changed = False
        panes = {}
        for t in self.tasks:
            if t.get('done') or t['paused']:
                continue
            if 'when' in t:
                if now < t['_due']:
                    continue
                if t.get('on') is None and not t['once'] and now-t['_due']>300:
                    t['runs']=(t['runs']+[dict(at=iso(t['_due']),outcome='missed')])[-10:]
                self.fire(t, dict(ev='time', at=iso(now)), now)
                if t['once'] or t.get('done'):
                    t['done'] = True
                    t.pop('next', None)
                else:
                    t['_due'] = due(t['when'], now, bool(t.get('prompt')))
                    t['next'] = iso(t['_due'])
                changed = True
            elif now >= t['_expires']:
                t['done'] = True
                t['runs'] = (t['runs'] + [dict(at=iso(now), outcome='missed')])[-10:]
                changed = True
            elif poll:
                pane = t['pane']
                try:
                    if pane not in panes:
                        panes[pane] = self.commands(pane)
                except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
                    continue
                current, prior = panes[pane], t['_seen']
                if current == prior:
                    continue
                overlap = min(len(current), len(prior))
                while overlap and current[:overlap] != prior[-overlap:]:
                    overlap -= 1
                for ev in current[overlap:]:
                    self.fire(t, ev, now)
                    if t.get('done'):
                        break
                t['_seen'] = current
                changed = True
        if changed:
            self.save()
        return any(not t['paused'] and not t.get('done') for t in self.tasks)
