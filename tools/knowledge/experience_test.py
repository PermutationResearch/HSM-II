import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch
import experience
from experience_fixture import reviewer, sign
from experience import Journal, transform


class ExperienceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name)
        self.log = self.path/'events'
        self.log.write_text('{"tool":"edit","failed":true,"output":"old is not in the file (private)"}\n'*2)
        self.secret,self.policy = reviewer(self.path)
        adapter=patch('experience.verify_signature',lambda packet,proof: experience.verify_packet(self.policy,packet,proof))
        adapter.start()
        self.addCleanup(adapter.stop)
        self.j = Journal(self.path, self.path, 'session-a')
        self.addCleanup(self.j.db.close)
        self.j.observe(self.log)
        self.failure = self.j.inventory()['failures'][0]['evidence']

    def propose(self, replacement='B'):
        self.j.actor = 'session-a'
        return self.j.propose(dict(name='example', lesson='convert once', evidence=[self.failure],
            steps=[dict(op='require',text='!'),dict(op='replace',old='A',new=replacement)],
            tests=[dict(input='A!',expected=replacement+'!')]))['version']

    def proof(self,v):
        return sign(self.secret,(experience.encode(self.j.packet(v))+'\n').encode())

    def test_signed_review_and_replay(self):
        v=self.propose()
        self.j.actor='reviewer'
        cases=[dict(input='other A!',expected='other B!')]
        self.j.review(v,cases)
        self.assertRaises(ValueError,self.j.activate,v)
        initial=self.proof(v)
        self.assertRaises(ValueError,self.j.activate,v,dict(initial,reviewer="wrong"))
        self.j.review(v,cases)
        self.assertRaises(ValueError,self.j.activate,v,initial)
        current=self.proof(v)
        with patch('time.time',return_value=10**12):
            self.assertRaises(ValueError,self.j.activate,v,current)
        self.j.activate(v,current)
        self.j.db.commit()
        self.policy.write_text('')
        other=Journal(self.path,self.path,'session-b')
        self.addCleanup(other.db.close)
        self.assertRaises(ValueError,other.tool,dict(action='use',input='A!',version=v))
        self.assertFalse(other.inventory(True))

    def test_reviewer_replays_the_exact_challenge(self):
        v=self.propose()
        self.j.actor='reviewer'
        cases=[dict(input='other A!',expected='other B!')]
        self.j.review(v,cases)
        packet=self.j.packet(v)
        self.assertTrue(experience.replay_packet(packet,cases)['verified'])
        self.assertRaises(ValueError,experience.replay_packet,packet,[dict(input='other A!',expected='WRONG')])
        equivalent=[dict(input='different A!',expected='different B!')]
        self.assertEqual(experience.evaluate(packet['candidate'],equivalent)['passed'],1)
        with self.assertRaisesRegex(ValueError,'review cases differ'):
            experience.replay_packet(packet,equivalent)
        packet['candidate']['steps'][1]['new']='different'
        self.assertRaises(ValueError,experience.replay_packet,packet,cases)

    def test_retrieve_and_match_edits(self):
        v=self.approve('B')
        request=dict(path='demo.py',tool='read',text='A!')
        self.assertEqual(self.j.match_read(request)['proposed'],'B!')
        self.assertIsNone(self.j.match_read(dict(request,text='AA!')))
        self.assertIsNone(self.j.match_read(dict(request,tool='edit',text='B!')))
        self.assertEqual(self.j.latest('preview',v)['id'],self.j.latest('applied',v)['preview'])
        self.j.withdraw(v,'rollback')
        self.assertIsNone(self.j.match_read(request))

    def test_monthly_outcomes_signed_followup_and_quarantine(self):
        v=self.approve('B')
        for idx,actor in enumerate(('session-first','session-second','session-third')):
            self.j.actor=actor
            req=dict(tool='read',path='demo.py',text='1\tA!\n')
            with patch('experience.time.time_ns', return_value=(1704067200+idx*32*86400)*10**9):
                self.j.match_read(req)
                attempt=self.j.resolve(req)['id']
                self.j.verify(dict(req,id=attempt,text='1\tB!\n'))
            packet=self.j.outcome_packet(v,attempt)
            packet.update(verdict='pass' if idx<2 else 'fail',evidence='a'*64)
            proof=sign(self.secret,(experience.encode(packet)+'\n').encode())
            receipt=dict(packet=packet,proof=proof)
            self.assertRaises(ValueError,self.j.assess,receipt)
            self.j.actor='local-reviewer'
            self.assertRaises(ValueError,self.j.assess,dict(receipt,packet=dict(packet,evidence='b'*64)))
            self.j.assess(receipt)
            self.assertRaises(ValueError,self.j.assess,receipt)
            self.j.db.commit()
            self.j.db.close()
            self.j=Journal(self.path,self.path,'session-next')
        rows=self.j.tool(dict(action='outcomes',version=v))
        self.assertEqual([x['month'] for x in rows],['2024-01','2024-02','2024-03'])
        self.assertEqual([x['passed'] for x in rows],[1,1,0])
        self.assertEqual([x['failed'] for x in rows],[0,0,1])
        self.assertEqual(self.j.inventory()['active'],[])
        self.policy.write_text('')
        self.assertEqual(sum(x['untrusted'] for x in self.j.outcomes()),3)

    def test_late_failure_skips_superseded_version_on_rollback(self):
        first=self.approve('B')
        old=self.approve('C')
        self.j.actor='session-user'
        req=dict(tool='read',path='demo.py',text='1\tA!\n')
        self.j.match_read(req)
        attempt=self.j.resolve(req)['id']
        self.j.verify(dict(req,id=attempt,text='1\tC!\n'))
        current=self.approve('D')
        self.j.actor='local-reviewer'
        packet=self.j.outcome_packet(old,attempt)
        packet.update(verdict='fail',evidence='a'*64)
        proof=sign(self.secret,(experience.encode(packet)+'\n').encode())
        self.j.assess(dict(packet=packet,proof=proof))
        self.j.db.commit()
        other=Journal(self.path,self.path,'local-reviewer')
        self.addCleanup(other.db.close)
        self.assertEqual(other.active['example'],current)
        self.assertEqual(other.status(old),'withdrawn')
        self.assertEqual(other.withdraw(current,'rollback')['restored'],first)
        self.assertEqual(other.outcomes(old)[0]['failed'],1)


    def test_private_release_excludes_cases_and_enforces_controls(self):
        v=self.propose()
        self.assertRaises(ValueError,self.j.private_request,v)
        self.j.actor='local-reviewer'
        draft=self.j.private_request(v)
        good=dict(input='hidden A!',expected='hidden B!')
        keep=dict(input='AA!',expected='AA!')
        for cases in ([good,good],[good,dict(input='A!',expected='B!')],
                      [good,dict(input='A other!',expected='B other!')],
                      [good,dict(input='A wrong!',expected='A wrong!')]):
            self.assertRaises(ValueError,experience.complete_private_request,draft,cases)
        def receipt(d):
            packet=experience.complete_private_request(d,[good,keep])
            self.assertTrue(experience.replay_packet(packet,[good,keep])['verified'])
            return dict(packet=packet,proof=sign(self.secret,(experience.encode(packet)+'\n').encode()))
        stale=receipt(draft)
        current=receipt(self.j.private_request(v))
        self.assertRaises(ValueError,self.j.accept_bundle,stale)
        self.assertNotIn('hidden',experience.encode(current))
        self.assertRaises(ValueError,self.j.accept_bundle,dict(current,packet=dict(current['packet'],project='wrong')))
        self.assertEqual(self.j.accept_bundle(current)['active'],v)
        self.assertRaises(ValueError,self.j.accept_bundle,current)
        self.j.db.commit()
        client=Journal(self.path,self.path,'session-remote')
        self.addCleanup(client.db.close)
        self.assertEqual(client.tool(dict(action='use',version=v,input='A 2!'))['output'],'B 2!')

    def test_followups_survive_history_limit_and_close_after_receipt(self):
        v=self.approve('B')
        req=dict(tool='read',path='file.py',text='1\tA!\n')
        self.j.match_read(req)
        attempt=self.j.resolve(req)['id']
        self.j.verify(dict(req,id=attempt,text='1\tB!\n'))
        for _ in range(70):
            self.j.match_read(req)
        self.j.db.commit()
        other=Journal(self.path,self.path,'local-reviewer')
        self.addCleanup(other.db.close)
        self.assertFalse(any(e['event']=='repair' for e in other.tool(dict(action='history'))))
        self.assertEqual(other.followups()[0]['repair'],attempt)
        packet=other.outcome_packet(v,attempt)
        packet.update(verdict='pass',evidence='e'*64)
        other.assess(dict(packet=packet,proof=sign(self.secret,(experience.encode(packet)+'\n').encode())))
        self.assertFalse(other.followups())

    def test_paired_trends_separate_budget_task_runner_and_model(self):
        v=self.approve('B')
        row=dict(baseline=1,treatment=2,mode='matched',model='fixture',runner='v1',tasks='pack',
                 budget={'calls':1},os='test',pairs=3,versions=[v,'other'])
        for change in ({},{'budget':{'calls':2}},{'model':'different'},{'runner':'v2'},
                       {'tasks':'second'},{'treatment':3}):
            for item in row['versions']:
                self.j.record('benchmark',item,dict(row,**change))
        results=self.j.trends()
        self.assertEqual(len(results),5)
        self.assertEqual(sum(r['runs'] for r in results),6)
        self.assertEqual(results[0]['delta_change'],1)
        self.assertTrue(all(r['delta_change'] is None for r in results[1:]))

    def test_bound_repair(self):
        v=self.approve('B')
        req=dict(tool='read',path='demo.py',text='1\t  A!\n2\tkeep\n')
        with self.assertRaises(ValueError):
            self.j.resolve(req)
        self.j.match_read(req)
        for stale in (dict(req,path='other.py'),dict(req,text=req['text']+'3\tnew\n')):
            with self.assertRaises(ValueError):
                self.j.resolve(stale)
        plan=self.j.resolve(req)
        self.assertEqual(json.loads(plan['edit']),dict(path='demo.py',old='  A!',new='  B!'))
        self.assertEqual(self.j.verify(dict(req,id=plan['id']))['status'],'mismatch')
        plan=self.j.resolve(req)
        actual=dict(req,id=plan['id'],text=req['text'].replace('A','B'))
        self.assertEqual(self.j.verify(actual)['status'],'verified')
        self.assertEqual(self.j.resolve(dict(req,text='1\tAA!'))['status'],'unchanged')
        self.j.withdraw(v,'rollback')
        self.assertEqual(self.j.resolve(req)['status'],'unchanged')

    def approve(self, replacement):
        v = self.propose(replacement)
        self.j.actor='independent'
        self.j.review(v,[dict(input='other A!',expected='other '+replacement+'!')])
        self.j.activate(v,self.proof(v))
        return v

    def test_cursors_recurring_and_privacy(self):
        self.j.observe(self.log)
        failures=self.j.inventory()['failures']
        self.assertEqual(failures[0]['count'],2)
        self.assertNotIn('private',json.dumps(failures))
        self.assertRaises(sqlite3.IntegrityError,self.j.db.execute,'DELETE FROM events')

    def test_deny_unverified_stale_and_wrong_reviewer(self):
        v=self.propose()
        self.assertRaises(ValueError,self.j.activate,v)
        self.assertRaises(ValueError,self.j.review,v,[dict(input='xA!',expected='xB!')])
        self.j.actor='independent'
        self.assertRaises(ValueError,self.j.review,v,[dict(input='A!',expected='B!')])
        self.j.review(v,[dict(input='aA!',expected='aB!')])
        self.j.review(v,[dict(input='bA!',expected='wrong')])
        self.assertRaises(ValueError,self.j.activate,v)
        self.j.review(v,[dict(input='aA!',expected='aB!')])
        self.approve('C')
        self.assertRaises(ValueError,self.j.activate,v)

    def test_successor_dispute_and_restore(self):
        old=self.approve('B')
        new=self.approve('C')
        self.assertRaises(ValueError,self.j.tool,dict(action='use',version=old,input='A!'))
        self.j.tool(dict(action='counterexample',version=new,input='X A!',expected='X B!'))
        self.assertEqual(self.j.active['example'],new)
        self.j.withdraw(new,'rollback')
        self.assertEqual(self.j.active['example'],old)
        self.assertRaises(ValueError,self.j.activate,new)
        self.j.withdraw(old,'revoke')
        self.assertFalse(self.j.active)
        self.assertTrue(self.j.latest('proposal',new))

    def test_other_session_receives_only_matching_previews(self):
        v=self.approve('B')
        self.j.db.commit()
        second=Journal(self.path,self.path,'session-b')
        self.addCleanup(second.db.close)
        for text in ['unrelated', 'AA!', 'A']:
            self.assertFalse(second.tool(dict(action='list',input=text))['active'])
        self.assertEqual(second.tool(dict(action='list',input='A!'))['previews'][0]['proposed'],'B!')
        second.tool(dict(action='use',input='A!',version=v))
        self.assertTrue(second.latest('use',v)['different_session'])
        other=self.path/'other'
        other.mkdir()
        separate=Journal(self.path,other,'session-b')
        self.addCleanup(separate.db.close)
        self.assertFalse(separate.active)

    def test_recurring_failures_propose_once(self):
        self.j.observe(self.log)
        pending=self.j.inventory()['proposals']
        self.assertEqual(len(pending),1)
        self.assertEqual(pending[0]['status'],'pending')
        self.assertEqual(len(self.j.candidate(pending[0]['version'])['evidence']),2)

    def test_explicit_session_grant_revoke_and_expiry(self):
        from unittest.mock import patch
        actor='session-'+'a'*24
        v=self.approve('B')
        self.assertRaises(ValueError,self.j.grant,actor,['inspect'],1)
        self.j.actor='local-reviewer'
        self.j.grant('default',[],0)
        self.j.grant(actor,['inspect','use'],1)
        self.j.actor=actor
        self.assertRaises(ValueError,self.j.tool,dict(action='propose',lesson='unsafe'))
        self.assertTrue(self.j.tool(dict(action='list',input='A!'))['previews'])
        with patch('time.time',return_value=10**12):
            self.assertRaises(ValueError,self.j.tool,dict(action='use',version=v,input='A!'))
        self.j.actor='local-reviewer'
        self.j.grant(actor,[],0)
        self.j.actor=actor
        self.assertEqual(self.j.tool(dict(action='list'))['rights'],[])
        self.assertRaises(ValueError,self.j.tool,dict(action='history'))

    def test_no_shell_or_invented_failure(self):
        self.assertRaises(ValueError,transform,[dict(op='shell')],'x')
        self.assertRaises(ValueError,self.j.propose,dict(name='bad',lesson='text',evidence=['fake']))


if __name__ == '__main__':
    unittest.main()
