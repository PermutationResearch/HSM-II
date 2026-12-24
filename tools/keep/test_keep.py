"""Runs the built program in real terminals. Build it first:
blood build -o keep && python3 -m unittest test_keep.py"""
import fcntl, json, os, pty, select, signal, struct, subprocess, tempfile, termios, time, unittest
from pathlib import Path

BIN = os.environ.get("KEEP_BIN", str(Path(__file__).with_name("keep")))


class Window:
    """A terminal with `keep run NAME -- WORDS` in it, as the app opens one."""

    def __init__(self, home, name, *words, rows=24, cols=80):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            # Without this, a missing program leaves a second copy of the tests running.
            try:
                os.environ.update(HSM_KEEP_DIR=home, TERM="xterm-256color", PS1="$ ")
                os.execv(BIN, [BIN, "run", name, *(["--", *words] if words else [])])
            finally:
                os._exit(127)
        self.size(rows, cols)
        self.seen = b""

    def size(self, rows, cols):
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def type(self, text):
        os.write(self.fd, text.encode())

    def until(self, text, seconds=8):
        end = time.time() + seconds
        while text.encode() not in self.seen:
            left = end - time.time()
            if left <= 0:
                raise AssertionError(f"{text!r} did not come; got {self.seen[-600:]!r}")
            if select.select([self.fd], [], [], left)[0]:
                try:
                    more = os.read(self.fd, 65536)
                except OSError:
                    more = b""
                if not more:
                    raise AssertionError(f"ended before {text!r}; got {self.seen[-600:]!r}")
                self.seen += more
        return self.seen

    def code(self):
        """Reads to the end and returns the exit code."""
        while True:
            try:
                if not os.read(self.fd, 65536):
                    break
            except OSError:
                break
        os.close(self.fd)
        return os.waitstatus_to_exitcode(os.waitpid(self.pid, 0)[1])

    def shut(self):
        os.kill(self.pid, signal.SIGKILL)
        os.waitpid(self.pid, 0)
        os.close(self.fd)


class Keep(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="k", dir="/tmp")
        self.home = folder.name + "/k"
        self.addCleanup(folder.cleanup)
        self.addCleanup(lambda: [self.keep("end", a["name"]) for a in self.list()])

    def keep(self, *words):
        return subprocess.run([BIN, *words], env={**os.environ, "HSM_KEEP_DIR": self.home}, capture_output=True, text=True, timeout=20)

    def list(self):
        return json.loads(self.keep("list", "--json").stdout)

    def wait_for(self, what):
        for _ in range(100):
            if what():
                return
            time.sleep(0.05)
        self.fail("it did not happen")

    def test_a_program_outlives_its_window_and_comes_back_as_it_was(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo first; read x; echo got $x; read y; exit 7")
        w.until("first")
        w.shut()
        self.wait_for(lambda: [a["attached"] for a in self.list()] == [False])
        w = Window(self.home, "a")
        w.until("first")
        w.type("hello\n")
        w.until("got hello")
        w.type("\n")
        self.assertEqual(w.code(), 7)
        self.assertEqual(self.list(), [])

    def test_output_that_came_meanwhile_is_there(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo ready; sleep 0.4; seq 1 500; echo last; sleep 60")
        w.until("ready")
        w.shut()
        time.sleep(1)
        w = Window(self.home, "a")
        got = w.until("last")
        self.assertIn(b"\r\n250\r\n", got)
        w.shut()

    def test_full_screen_modes_and_status_come_back(self):
        draw = r"printf 'under\033]2;Name\007\033[?1049h\033[2J\033[3;5Hover\033[?2004h\033[?1002h\033[?1006h\033[>1u\033]7501;state=blocked\033\\'; sleep 60"
        w = Window(self.home, "a", "/bin/sh", "-c", draw)
        w.until("state=blocked")
        w.shut()
        w = Window(self.home, "a")
        got = w.until("state=blocked")
        for part in [b"under", b"\x1b[?1049h", b"over", b"\x1b[?2004h", b"\x1b[?1002h", b"\x1b[?1006h", b"\x1b[>1u", b"\x1b]2;Name\x07"]:
            self.assertIn(part, got)
        self.assertLess(got.index(b"under"), got.index(b"\x1b[?1049h"))
        w.shut()

    def test_a_question_is_answered_once_with_or_without_a_window(self):
        ask = r"""stty raw -echo; echo ready; sleep 0.5; printf '\033[c'; dd bs=1 count=4 2>/dev/null | od -c; echo done; sleep 60"""
        w = Window(self.home, "a", "/bin/sh", "-c", ask)
        w.until("ready")
        w.shut()
        time.sleep(1.2)
        w = Window(self.home, "a")
        self.assertIn(b"033   [   ?", w.until("done"))
        w.shut()

    def test_the_program_knows_the_size_of_its_window(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "while read x; do stty size; done", rows=30, cols=90)
        time.sleep(0.5)
        w.type("\n")
        w.until("30 90")
        w.size(41, 101)
        time.sleep(0.3)
        w.type("\n")
        w.until("41 101")
        w.shut()

    def test_a_short_program_shows_all_it_said_and_its_code(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo quick; exit 3")
        w.until("quick")
        self.assertEqual(w.code(), 3)

    def test_a_job_left_behind_does_not_hold_the_end(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "sleep 30 & echo gone; exit 0")
        w.until("gone")
        start = time.time()
        self.assertEqual(w.code(), 0)
        self.assertLess(time.time() - start, 5)

    def test_end_ends_it_and_a_second_window_takes_over(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; sleep 60")
        w.until("here")
        other = Window(self.home, "a")
        other.until("here")
        self.assertEqual(w.code(), 1)
        self.assertEqual(self.keep("end", "a").returncode, 0)
        self.assertNotEqual(other.code(), 0)
        self.wait_for(lambda: self.list() == [])
        self.assertEqual(self.keep("end", "a").returncode, 1)

    def test_a_large_paste_arrives_whole(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "stty raw -echo; echo ready; head -c 300000 | cksum; sleep 60")
        w.until("ready")
        text = ("0123456789abcdef" * 20000)[:300000]
        want = subprocess.run(["cksum"], input=text.encode(), capture_output=True).stdout.split()[0].decode()
        sent = 0
        while sent < len(text):
            sent += os.write(w.fd, text[sent : sent + 512].encode())
        w.until(want)
        w.shut()

    def test_a_keeper_that_was_killed_leaves_nothing_on_the_list(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; sleep 60")
        w.until("here")
        found = subprocess.run(["lsof", "-t", self.home + "/a.sock"], capture_output=True, text=True).stdout.split()
        for pid in found:
            os.kill(int(pid), signal.SIGKILL)
        self.assertEqual(w.code(), 1)
        self.assertEqual(self.list(), [])
        self.assertEqual(os.listdir(self.home), [])
        # The name can be used again.
        w = Window(self.home, "a", "/bin/sh", "-c", "echo again; sleep 60")
        w.until("again")
        w.shut()

    def test_only_a_window_starts_the_program(self):
        os.mkdir(self.home, 0o700)
        keeper = subprocess.Popen([BIN, "hold", "a", "--", "/bin/sh", "-c", "stty size; sleep 60"], env={**os.environ, "HSM_KEEP_DIR": self.home})
        self.wait_for(lambda: os.listdir(self.home))
        self.list()
        w = Window(self.home, "a", rows=33, cols=77)
        w.until("33 77")
        w.shut()
        self.keep("end", "a")
        self.assertEqual(keeper.wait(5), 0)

    def test_names_cannot_leave_the_folder_and_nobody_else_gets_in(self):
        self.assertEqual(self.keep("run", "../a", "--", "/bin/sh").returncode, 1)
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; sleep 60")
        w.until("here")
        self.assertEqual(os.stat(self.home).st_mode & 0o777, 0o700)
        w.shut()


if __name__ == "__main__":
    unittest.main()
