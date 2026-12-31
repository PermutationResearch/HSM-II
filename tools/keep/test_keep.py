"""Runs the built program in real terminals. Build it first:
blood build -o keep && python3 -m unittest test_keep.py"""
import fcntl, json, os, pty, select, signal, socket, struct, subprocess, tempfile, termios, time, unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread

BIN = os.environ.get("KEEP_BIN", str(Path(__file__).with_name("keep")))


class Window:
    """A terminal with `keep run NAME -- WORDS` in it, as the app opens one."""

    def __init__(self, home, name, *words, rows=24, cols=80, save_alternate=False):
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            # Without this, a missing program leaves a second copy of the tests running.
            try:
                os.environ.update(HSM_KEEP_DIR=home, TERM="xterm-256color", PS1="$ ")
                os.environ["HSM_KEEP_SAVE_ALTERNATE"] = "1" if save_alternate else "0"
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

    def test_publish_one_recording_without_live_access(self):
        clips = Path(self.home, "clips")
        clips.mkdir(parents=True)
        name = "demo.cast"
        text = "</script><script>throw 123</script> 🎸"
        cast = '{"version":2}\n' + json.dumps([0, "o", text], ensure_ascii=False) + "\n"
        (clips / name).write_text(cast)
        (clips / "another.cast").write_text("other recording")
        requests = []

        class Handler(BaseHTTPRequestHandler):
            def do_PUT(self):
                requests.append((self.path, self.headers["Content-Type"],
                                 self.rfile.read(int(self.headers["Content-Length"])).decode()))
                self.send_response(403 if self.path == "/private" else 201)
                self.end_headers()

            def log_message(self, *args):
                pass

        server = HTTPServer(("127.0.0.1", 0), Handler)
        worker = Thread(target=server.serve_forever, args=(0.05,))
        worker.start()
        self.addCleanup(server.server_close)
        self.addCleanup(worker.join)
        self.addCleanup(server.shutdown)
        root = f"http://127.0.0.1:{server.server_port}"
        url = root + "/demo.html"
        sent = self.keep("publish", name, url + "?signature=local-fixture")
        self.assertEqual(sent.returncode, 0, sent.stderr)
        self.assertEqual(sent.stdout, url + "\n")
        self.assertEqual(len(requests), 1)
        target, content_type, page = requests[0]
        self.assertEqual(target, "/demo.html?signature=local-fixture")
        self.assertIn("text/html", content_type)
        self.assertEqual(page.count("</script>"), 1)
        self.assertNotIn("/call", page)
        self.assertNotIn("other recording", page)
        self.assertNotIn("local-fixture", page)
        self.assertEqual(json.JSONDecoder().raw_decode(page.split("const cast = ", 1)[1])[0], cast)
        self.assertNotEqual(self.keep("publish", "../demo.cast", url).returncode, 0)
        self.assertNotEqual(self.keep("publish", name, "file:///tmp/keep.html").returncode, 0)
        denied = self.keep("publish", name, root + "/private")
        self.assertNotEqual(denied.returncode, 0)
        self.assertEqual(denied.stdout, "")
        self.assertEqual(len(requests), 2)
        self.assertEqual(list(Path(self.home).glob("publish-*.html")), [])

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

    def test_show_reads_a_slow_screen_in_many_pieces(self):
        os.mkdir(self.home)
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(self.home + "/slow.sock")
            server.listen()
            server.settimeout(5)
            with subprocess.Popen([BIN, "show", "slow", "--all"],
                                  env={**os.environ, "HSM_KEEP_DIR": self.home},
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as client:
                with server.accept()[0] as peer:
                    peer.settimeout(5)
                    self.assertEqual(peer.recv(6, socket.MSG_WAITALL), struct.pack("<cIB", b"v", 1, 1))
                    # More than twenty reads, with the last byte arriving after one second.
                    peer.sendall(struct.pack("<cI", b"c", 25))
                    for _ in range(25):
                        time.sleep(0.05)
                        peer.sendall(b"x")
                out, err = client.communicate(timeout=5)
                self.assertEqual(client.returncode, 0, err)
                self.assertEqual(out, b"x" * 25 + b"\n")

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
        self.assertEqual([f for f in os.listdir(self.home) if not f.endswith(".lines")], [])
        # The name can be used again.
        w = Window(self.home, "a", "/bin/sh", "-c", "echo again; sleep 60")
        w.until("again")
        w.shut()

    def killed(self, name):
        found = subprocess.run(["lsof", "-t", self.home + "/" + name + ".sock"], capture_output=True, text=True).stdout.split()
        for pid in found:
            os.kill(int(pid), signal.SIGKILL)

    def test_the_lines_come_back_when_the_keeper_is_gone(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo remembered; sleep 60")
        w.until("remembered")
        self.wait_for(lambda: os.path.exists(self.home + "/a.lines"))
        self.assertEqual(os.stat(self.home + "/a.lines").st_mode & 0o777, 0o600)
        self.killed("a")
        w.code()
        w = Window(self.home, "a", "/bin/sh", "-c", "echo fresh; sleep 60")
        got = w.until("fresh")
        self.assertIn(b"remembered", got)
        self.assertIn(b"from before the restart", got)
        w.shut()
        # Ended for good, it leaves nothing.
        self.keep("end", "a")
        self.wait_for(lambda: not os.path.exists(self.home + "/a.lines"))

    def written(self, name="a"):
        try:
            with open(self.home + "/" + name + ".lines", "rb") as f:
                return f.read()
        except FileNotFoundError:
            return None

    def test_large_scrollback_survives_restart_and_reattachment(self):
        self.assertEqual(self.keep("lines", "4000").returncode, 0)
        w = Window(self.home, "a", "/bin/sh", "-c", "seq 10001 14500; echo done; sleep 60")
        w.until("done")
        self.wait_for(lambda: b"14500" in (self.written() or b""))
        self.assertNotIn(b"10001", self.written())
        self.assertIn(b"10600", self.written())
        self.assertIn("10600", self.keep("show", "a", "--all").stdout)
        self.killed("a")
        w.code()
        w = Window(self.home, "a", "/bin/sh", "-c", "echo fresh; sleep 60")
        got = w.until("fresh")
        self.assertIn(b"10600", got)
        self.assertIn(b"14500", got)
        self.assertNotIn(b"10001", got)
        w.shut()

    def test_opted_in_alternate_screen_is_restored_as_history(self):
        say = r"printf 'primary text\033[?1049h\033[2J\033[3;5Heditor text'; sleep 60"
        w = Window(self.home, "a", "/bin/sh", "-c", say, save_alternate=True)
        w.until("editor text")
        self.wait_for(lambda: b"editor text" in (self.written() or b""))
        self.killed("a")
        w.code()
        w = Window(self.home, "a", "/bin/sh", "-c", "echo fresh; sleep 60")
        got = w.until("fresh")
        self.assertLess(got.index(b"primary text"), got.index(b"editor text"))
        self.assertLess(got.index(b"editor text"), got.index(b"from before the restart"))
        self.assertNotIn(b"\x1b[?1049h", got)
        w.shut()

    def test_the_lines_are_not_written_through_a_link(self):
        os.mkdir(self.home, 0o700)
        other = self.home + "/other"
        with open(other, "w") as f:
            f.write("mine")
        os.symlink(other, self.home + "/a.lines")
        w = Window(self.home, "a", "/bin/sh", "-c", "echo there; sleep 60")
        w.until("there")
        self.wait_for(lambda: not os.path.islink(self.home + "/a.lines") and b"there" in (self.written() or b""))
        self.assertEqual(os.stat(self.home + "/a.lines").st_mode & 0o777, 0o600)
        with open(other) as f:
            self.assertEqual(f.read(), "mine")
        w.shut()

    def test_nothing_is_written_from_the_other_screen_or_at_a_password_prompt(self):
        say = "echo plain; sleep 2; printf '\\033[?1049h'; echo in-an-editor; read a; printf '\\033[?1049l'; stty -echo; echo while-hidden; read b; stty echo; echo after; sleep 60"
        w = Window(self.home, "a", "/bin/sh", "-c", say)
        w.until("in-an-editor")
        self.wait_for(lambda: b"plain" in (self.written() or b""))
        time.sleep(1.5)
        self.assertNotIn(b"in-an-editor", self.written())
        w.type("\n")
        w.until("while-hidden")
        time.sleep(2.5)
        self.assertNotIn(b"while-hidden", self.written())
        w.type("\n")
        w.until("after")
        self.wait_for(lambda: b"after" in self.written())
        self.assertNotIn(b"in-an-editor", self.written())
        w.shut()

    def test_a_program_that_ends_takes_its_lines_along(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; read x; exit 3")
        w.until("here")
        self.wait_for(lambda: self.written() is not None)
        w.type("\n")
        self.assertEqual(w.code(), 3)
        self.wait_for(lambda: self.written() is None)

    def test_a_shutdown_leaves_the_lines_whichever_ends_first(self):
        # One program dies of the signal, the other catches it and exits, as zsh does.
        dies = "echo remembered; sleep 60"
        exits = "trap 'exit 1' HUP TERM; echo remembered; while :; do sleep 0.1; done"
        cases = [(say, how, first) for say in (dies, exits) for how in (signal.SIGTERM, signal.SIGHUP) for first in ("program", "keeper")]
        for n, (say, how, first) in enumerate(cases):
            with self.subTest(say=say, signal=how.name, first=first):
                name = f"s{n}"
                w = Window(self.home, name, "/bin/sh", "-c", say)
                w.until("remembered")
                self.wait_for(lambda: b"remembered" in (self.written(name) or b""))
                program = next(a["pid"] for a in self.list() if a["name"] == name)
                sock = self.home + "/" + name + ".sock"
                keeper = int(subprocess.run(["lsof", "-t", sock], capture_output=True, text=True).stdout.split()[0])
                order = [program, keeper] if first == "program" else [keeper, program]
                os.kill(order[0], how)
                time.sleep(0.5)
                try:
                    os.kill(order[1], how)
                except ProcessLookupError:
                    pass
                w.code()
                time.sleep(2)
                self.assertIn(b"remembered", self.written(name) or b"")

    def test_a_program_ended_by_anothers_signal_keeps_its_lines(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; sleep 60")
        w.until("here")
        self.wait_for(lambda: self.written() is not None)
        os.kill(self.list()[0]["pid"], signal.SIGKILL)
        w.code()
        time.sleep(2.5)
        self.assertIn(b"here", self.written())

    def test_how_many_lines_are_kept_is_set_and_none_removes_them(self):
        self.assertEqual(self.keep("lines", "2").returncode, 0)
        w = Window(self.home, "a", "/bin/sh", "-c", "seq 1001 1100; sleep 60")
        w.until("1100")
        self.wait_for(lambda: b"1100" in (self.written() or b""))
        self.assertIn(b"1076", self.written())
        self.assertNotIn(b"1070", self.written())
        self.assertEqual(self.keep("lines", "0").returncode, 0)
        self.assertIsNone(self.written())
        w.type("x\n")
        time.sleep(2.5)
        self.assertIsNone(self.written())
        w.shut()

    def test_old_leftovers_are_cleared(self):
        os.mkdir(self.home, 0o700)
        for name, days in [("old", 8), ("young", 6)]:
            with open(self.home + "/" + name + ".lines", "w") as f:
                f.write("left")
            then = time.time() - days * 86400
            os.utime(self.home + "/" + name + ".lines", (then, then))
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; sleep 60")
        w.until("here")
        self.assertIsNone(self.written("old"))
        self.assertIsNotNone(self.written("young"))
        w.shut()

    def test_pictures_are_shown_again_and_iterm2_ones_are_understood(self):
        png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgGAWjYBQAAAQAAAGbcwxZAAAAAElFTkSuQmCC"
        say = "printf '\\033]1337;File=inline=1;width=2:%s\\007ready\\n' " + png + "; sleep 60"
        w = Window(self.home, "a", "/bin/sh", "-c", say)
        got = w.until("ready")
        self.assertIn(b"\x1b_Ga=T,f=100,i=1900000001,q=2,c=2,m=0;", got)
        self.assertNotIn(b"1337", got)
        w.shut()
        self.wait_for(lambda: [a["attached"] for a in self.list()] == [False])
        w = Window(self.home, "a")
        got = w.until("i=1900000001,p=")
        self.assertIn(b"\x1b_Ga=t,f=100,i=1900000001", got)
        w.shut()

    def test_graphics_survive_reattachment_on_both_screens(self):
        # Two placements share one payload. The alternate screen also holds
        # an anonymous upload, whose assigned ID comes from the emulator.
        say = (
            r"printf '\033_Ga=T,f=32,s=1,v=1,i=7,p=11,c=2,r=1,C=1;/wAA/w==\033\\"
            r"\033[?1049h\033[3;4H\033_Ga=p,i=7,p=12,c=4,r=2,z=-1,C=1\033\\"
            r"\033[5;6H\033_Ga=T,f=32,s=1,v=1,C=1;AP8A/w==\033\\ready'; sleep 60"
        )
        w = Window(self.home, "a", "/bin/sh", "-c", say)
        w.until("ready")
        w.shut()
        self.wait_for(lambda: [a["attached"] for a in self.list()] == [False])
        w = Window(self.home, "a")
        got = w.until("AP8A/w==")
        primary, alternate = got.split(b"\x1b[?1049h", 1)
        self.assertEqual(got.count(b"/wAA/w=="), 1)
        self.assertIn(b"a=p,i=7,p=11,c=2,r=1", primary)
        self.assertIn(b"\x1b[3;4H\x1b_Ga=p,i=7,p=12,c=4,r=2", alternate)
        self.assertIn(b",z=-1,", alternate)
        self.assertNotIn(b"AP8A/w==", primary)
        w.shut()

    def test_a_picture_on_screen_comes_back_when_the_keeper_is_gone(self):
        say = "printf '\\033_Ga=T,f=32,s=1,v=1,i=7;/wAA/w==\\033\\\\'; echo drawn; sleep 60"
        w = Window(self.home, "a", "/bin/sh", "-c", say)
        w.until("drawn")
        lines = Path(self.home) / "a.lines"
        self.wait_for(lambda: lines.exists() and b"a=p,i=7," in lines.read_bytes())
        self.killed("a")
        w.code()
        w = Window(self.home, "a", "/bin/sh", "-c", "echo fresh; sleep 60")
        got = w.until("fresh")
        self.assertIn(b"\x1b_Ga=t,f=32,s=1,v=1,i=7;/wAA/w==", got)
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

    def start(self, name, script, *more):
        r = self.keep("start", name, *more, "--", "/bin/sh", "-c", script)
        self.assertEqual((r.returncode, r.stdout, r.stderr), (0, "", ""))

    def test_a_script_can_start_read_type_and_wait_without_a_window(self):
        self.start("a", "stty size; read x; echo got $x; read y; exit 7", "--size", "90x30")
        self.assertEqual(self.keep("wait", "a", "--text", "30 90", "--timeout", "5").returncode, 0)
        self.assertEqual(self.keep("type", "a", "h\u00e9 there", "--enter").returncode, 0)
        self.assertEqual(self.keep("wait", "a", "--text", "got h\u00e9 there", "--timeout", "5").returncode, 0)
        self.assertEqual(self.keep("show", "a").stdout, "30 90\nh\u00e9 there\ngot h\u00e9 there\n")
        end = subprocess.Popen([BIN, "wait", "a", "--end"], env={**os.environ, "HSM_KEEP_DIR": self.home})
        time.sleep(0.3)
        self.assertIsNone(end.poll())
        self.keep("press", "a", "enter")
        self.assertEqual(end.wait(5), 7)
        self.assertEqual(self.list(), [])

    def test_a_script_shares_a_program_with_its_window(self):
        w = Window(self.home, "a", "/bin/sh", "-c", "echo here; read x; echo got $x; sleep 60")
        w.until("here")
        self.keep("type", "a", "hello", "--enter")
        w.until("got hello")
        self.assertEqual(self.keep("start", "a", "--", "/bin/sh").returncode, 1)
        w.type("x")
        w.until("x")
        w.shut()

    def test_waiting_for_quiet_a_state_or_too_long(self):
        self.start("a", r"printf '\033]7501;state=working\007'; sleep 1; printf '\033]2;Job\007\033]7501;state=blocked:msg=T2s/\007'; sleep 60")
        self.assertEqual(self.keep("wait", "a", "--state", "blocked", "--timeout", "5").returncode, 0)
        a = self.list()[0]
        self.assertEqual((a["state"], a["said"], a["title"], a["attached"]), ("blocked", "Ok?", "Job", False))
        self.assertIn("[blocked: Ok?]", self.keep("list").stdout)
        start = time.time()
        self.assertEqual(self.keep("wait", "a", "--idle", "1", "--timeout", "5").returncode, 0)
        self.assertGreater(time.time() - start, 0.5)
        self.assertEqual(self.keep("wait", "a", "--text", "never", "--timeout", "1").returncode, 124)
        for wrong in [[], ["--state", "fine"], ["--text"], ["--idle", "x"]]:
            self.assertEqual(self.keep("wait", "a", *wrong).returncode, 1, wrong)
        ended = subprocess.Popen([BIN, "wait", "a", "--text", "never"], env={**os.environ, "HSM_KEEP_DIR": self.home}, stderr=subprocess.PIPE)
        time.sleep(0.3)
        self.keep("end", "a")
        self.assertIn(b"ended first", ended.communicate(timeout=5)[1])
        self.assertEqual(ended.returncode, 1)

    def test_those_who_wait_and_leave_do_not_use_up_the_places(self):
        self.start("a", "read y; exit 7")
        for _ in range(70):
            self.assertEqual(self.keep("wait", "a", "--idle", "0").returncode, 0)
        env = {**os.environ, "HSM_KEEP_DIR": self.home}
        # More than one wait can hold at once: the last ones ask again and again.
        ends = [subprocess.Popen([BIN, "wait", "a", "--end"], env=env) for _ in range(16)]
        time.sleep(1)
        self.keep("type", "a", "x", "--enter")
        codes = [e.wait(10) for e in ends]
        self.assertGreaterEqual(codes.count(7), 12, codes)

    def test_a_program_that_is_not_there_is_not_started(self):
        r = self.keep("start", "a", "--", "no-such-program-here")
        self.assertEqual(r.returncode, 1)
        self.assertIn("there is no program no-such-program-here", r.stderr)

    def test_keys_are_sent_as_the_program_wants_them(self):
        self.start("a", r"stty raw -echo; echo ready; head -c 9 | od -An -c; printf '\033[?1h'; echo again; head -c 3 | od -An -c; sleep 60")
        self.keep("wait", "a", "--text", "ready", "--timeout", "5")
        self.assertEqual(self.keep("press", "a", "up", "ctrl-c", "alt-b", "tab").returncode, 0)
        self.assertEqual(self.keep("press", "a", "nonsense").returncode, 1)
        self.keep("press", "a", "esc", "esc")
        self.keep("wait", "a", "--text", "again", "--timeout", "5")
        self.keep("press", "a", "up")
        self.assertEqual(self.keep("wait", "a", "--text", "033   O   A", "--timeout", "5").returncode, 0)
        self.assertRegex(self.keep("show", "a").stdout, r"033 +\[ +A 003 033 +b +\\t 033")

    def test_what_a_script_reads_includes_the_lines_above_and_a_flood_does_not_stop_it(self):
        self.start("a", "yes flood | head -n 200000; seq 1 500; echo last; sleep 60")
        self.assertEqual(self.keep("wait", "a", "--text", "last", "--timeout", "15").returncode, 0)
        self.assertNotIn("\n250\n", self.keep("show", "a").stdout)
        self.assertIn("\n250\n", self.keep("show", "a", "--all").stdout)


if __name__ == "__main__":
    unittest.main()
