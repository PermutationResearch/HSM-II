from pathlib import Path
import tempfile
import unittest
from schedule import Scheduler, due


class Tasks(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name)
        self.notes, self.blocks = [], ''
        self.s = self.make()

    def make(self):
        return Scheduler(self.path, 'test', lambda src,ev,state: ('finished',dict(n=state.get('n',0)+1)),
                         lambda *args:self.blocks,lambda *args:self.notes.append(args))

    def test_window_resume(self):
        args=dict(by='plugin:example',spec={'title':'Time','when':'every 1m','check':'check'})
        self.s.action('schedule',args,0)
        self.s.tick(59)
        self.assertEqual(self.notes,[])
        self.s.tick(60)
        restored=self.make()
        restored.tick(120)
        self.assertEqual(restored.tasks[0]['_state']['n'],2)
        self.assertRaises(ValueError,restored.action,'cancel',dict(by='plugin:other',id=1))
        self.assertTrue(restored.action('cancel',dict(by='carly',id=1)))
        self.assertEqual(self.make().tasks,[])

    def test_command_watch_and_expiry(self):
        self.blocks='1\t✓\tearlier'
        args=dict(by='carly',spec=dict(title='build',on='command_finished',pane=1,prompt='review'))
        self.s.action('schedule',args,0)
        self.s.tick(10)
        self.assertFalse(self.notes)
        self.blocks+='\n4\t✗ 1 · 2s\tbuild'
        self.s.tick(12)
        self.s.tick(14)
        self.assertEqual(len(self.notes),1)
        self.assertEqual(self.s.tasks[0]['runs'][0]['outcome'],'queued')
        self.s.action('schedule',args,20)
        self.s.tick(50000)
        self.assertEqual(self.s.tasks[-1]['runs'][0]['outcome'],'missed')

    def test_acknowledgment_and_heartbeat(self):
        self.s.action('heartbeat',dict(by='carly',seconds=300),0)
        self.s.tick(300)
        args=dict(by='carly')
        queued=self.s.action('pending',args)
        self.assertEqual(queued[0]['id'],0)
        self.s.action('ack',dict(args,id=0,at=queued[0]['run']['at']))
        self.assertFalse(self.s.action('pending',args))
        self.s.action('heartbeat',dict(by='carly',seconds=0))
        self.assertFalse(self.s.tasks)

    def test_local_is_explicit(self):
        t=dict(title='Local',when='in 1s',prompt='Summarize',delivery='local')
        self.s.local=lambda prompt,data:'ok'
        self.assertRaises(ValueError,self.s.action,'schedule',dict(by='plugin:demo',spec=t),0)
        self.s.action('schedule',dict(by='carly',spec=t),0)
        self.s.tick(2)
        self.assertEqual(self.s.tasks[0]['runs'][0]['text'],'ok')
        self.assertFalse(self.s.action('pending',dict(by='carly')))

    def test_limits_and_calendar(self):
        for s in ['mon,thu 11:30','daily 18:00','weekdays 06:00','at 02:00','in 5m','every 1h']:
            self.assertGreater(due(s,100),100)
        self.assertRaises(ValueError,due,'every 4m',100,True)
        self.assertRaises(ValueError,due,'every 59s',100)


if __name__ == '__main__':
    unittest.main()
