"""Records small programs and steps through them. Build first:
  blood build -o rewind && python3 test_rewind.py
"""
import fcntl, os, pty, select, shutil, struct, subprocess, tempfile, termios, time, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("REWIND_BIN", os.path.join(HERE, "rewind"))
PACKAGE = 'Package {\n    name: "app"\n    version: "0.1.0"\n    toolchain: "0.0.23"\n    entry: "app.main"\n}\n'
MAIN = "pub fn main() needs { std.sys.Stdio } fails { std.sys.IoError } {\n"


class Rewind(unittest.TestCase):
    def setUp(self):
        self.dir = os.path.realpath(tempfile.mkdtemp(prefix="rewind-"))
        self.addCleanup(shutil.rmtree, self.dir)
        self.log = os.path.join(self.dir, "run.log")
        # The build folder is in HOME/.cache; a home of its own goes with the test.
        self.env = {**os.environ, "HOME": self.dir}

    def record(self, body, *options, words=(), version="0.0.23"):
        app = os.path.join(self.dir, "app")
        os.makedirs(app, exist_ok=True)
        with open(os.path.join(app, "package.blood"), "w") as f:
            f.write(PACKAGE.replace("0.0.23", version))
        with open(os.path.join(app, "main.blood"), "w") as f:
            f.write("namespace app\n" + body)
        done = subprocess.run([BIN, "record", "--dir", app, "--out", self.log, *options, "--", *words],
                              capture_output=True, text=True, env=self.env, stdin=subprocess.DEVNULL)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return done

    def play(self, steps):
        done = subprocess.run([BIN, "play", self.log, "--steps", steps], capture_output=True, text=True, env=self.env)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout.split("\n\nstep ")[-1] if steps.count(",") else done.stdout

    def test_back_from_a_crash_to_the_cause(self):
        done = self.record("fn pick(xs: Vec<i64>, i: u64) -> i64 { xs[i] }\n" + MAIN +
                           "    let at: u64 = 1\n    at += 6\n    let got = pick([1, 2], at)\n"
                           '    std.sys.Stdio.write_out("$got\\n")?\n}\n')
        self.assertIn("exit code was 101", done.stderr)
        end = self.play("end")
        self.assertIn("app.pick", end)
        self.assertIn("i = 7", end)
        self.assertIn("xs = [1, 2]", end)
        self.assertIn("the program stopped here", self.play("end,step"))
        cause = self.play("end,caller,who at")
        self.assertIn("this line made at 7", cause)
        self.assertIn(">     5      at += 6", cause)

    def test_values_of_each_kind(self):
        # The version the tools are pinned to does not describe tuples; the newest does.
        for version, pair in [("0.0.23", "pair = (…)"), ("0.0.26", "pair = (3, true)")]:
            with self.subTest(version):
                self.values_of_each_kind(version, pair)

    def values_of_each_kind(self, version, pair):
        self.record("""enum Mood { Calm, Loud }
struct Point { x: i32, y: f64, tag: str }
enum Shape { Empty, Circle(f64), Named { tag: str, n: u64 } }
fn size(s: Shape) -> u64 { match s { .Empty => 0, .Circle(_) => 1, .Named { n, .. } => n } }
""" + MAIN + """    let long = "a text that is longer than twenty-three bytes"
    let names: Vec<str> = ["ann", long.clone()]
    let small: i8 = -5
    let mood: Mood = .Loud
    let some: Option<str> = .Some("yes")
    let none: Option<str> = .None
    let count: Option<u32> = .Some(9)
    let p = Point { x: -1, y: 2.5, tag: "corner" }
    let m: Map<str, i64> = Map.new()
    m.insert("k", 7)
    let pair = (3u8, true)
    let last = 0u64
    last += 1
    let round: Shape = .Circle(1.5)
    let called: Shape = .Named { tag: "x", n: 4 }
    last += size(round) - 1
    let keep = "${names.len()} ${names[1]} ${small} ${mood is .Loud} ${some ?? ""} ${none ?? ""} ${count ?? 0} ${p.tag} ${p.x} ${p.y} ${m.len()} ${pair.0} ${pair.1} $last ${size(called)}"
    std.sys.Stdio.write_out("$keep\\n")?
}
""", version=version)
        text = self.play("line 23")
        for want in ['long = "a text that is longer than twenty-three bytes"', 'names = ["ann", "a text that is', "small = -5",
                     "mood = .Loud", "round = .Circle(…)", "called = .Named(…)", 'some = .Some("yes")', "none = .None", 'tag: "corner"', "x: -1", "y: 2.5",
                     'keys: ["k"], values: [7]', pair, "last = 1"]:
            self.assertIn(want, self.play("line 23,show " + want.split(" ")[0]) if " = " in want else text + self.play("line 23,show p") + self.play("line 23,show m"), want)

    def test_freed_and_reused_memory(self):
        # Each round's text goes where the last one was. It is alive again, not freed.
        self.record("fn eat(move s: str) -> u64 { s.len() }\n" + MAIN + """    let total: u64 = 0
    for i in 0..3u64 {
        let text = "round $i of a text too long to be kept inside"
        total += text.len()
        total += eat(move text)
        total += 0
    }
    std.sys.Stdio.write_out("$total\\n")?
}
""")
        for i in range(3):
            seen = self.play("line 7," + "line 7," * i + "show text")
            self.assertIn(f'text = "round {i} of a text', seen)
            self.assertIn("text = (freed or moved)", self.play("line 9," + "line 9," * i + "show text"))

    def test_next_goes_over_a_call_and_step_into_it(self):
        self.record("fn twice(x: i64) -> i64 {\n    let y = x * 2\n    y\n}\n" + MAIN +
                    '    let a = twice(4)\n    let b = twice(a)\n    std.sys.Stdio.write_out("$b\\n")?\n}\n')
        self.assertIn("app.twice", self.play("start,step"))
        self.assertIn(">     8 ", self.play("start,next"))
        self.assertIn(">     7 ", self.play("start,next,prev"))
        self.assertIn(">     8 ", self.play("start,step,step,out"))
        self.assertIn("x = 8", self.play("start,next,call twice"))
        self.assertIn("a = 8  by step 1, line 7", self.play("end,history a") + self.play("line 8,history a"))

    def test_a_full_recording_does_not_stop_the_program(self):
        done = self.record(MAIN + """    let n: u64 = 0
    while n < 300000 {
        n += 1
    }
    std.sys.Stdio.write_out("$n\\n")?
}
""", "--max", "2")
        self.assertIn("300000", done.stdout)
        self.assertIn("the recording is full", done.stderr)
        self.assertLessEqual(os.path.getsize(self.log), 2 << 20)
        self.assertIn("the recording was full here", self.play("end,step"))

    def test_words_and_children(self):
        # The child is a shell that would show REWIND_LOG if it had it.
        done = self.record("pub fn main() needs { std.sys.Host } fails { std.sys.IoError } {\n"
                           '    let cmd = std.sys.command("/bin/sh")\n'
                           '    for a in ["-c", "echo log=[$$REWIND_LOG]"] { std.sys.arg(mut cmd, a) }\n'
                           "    let done = std.sys.Process.run_status(cmd)?\n"
                           '    std.sys.Stdio.write_out("${done.stdout}${std.os.args()[0]}\\n")?\n}\n', words=["hello"])
        self.assertIn("log=[]\nhello", done.stdout)

    def test_tasks_at_the_same_time(self):
        self.record("""fn work(k: u64) -> u64 {
    let sum: u64 = 0
    for i in 0..200u64 { sum += i * k }
    sum
}
pub fn main() needs { std.sys.Host } fails { std.sys.IoError } {
    let all = provide { std.tasks.Tasks = std.tasks.PoolTasks } { std.tasks.par_map([1u64, 2, 3, 4], { k => work(k) }) }
    std.sys.Stdio.write_out("$all\\n")?
}
""")
        # Every task's own numbers, though their lines are mixed.
        for k in range(1, 5):
            text = self.play("start," + "call work," * k + "show k")
            mine = int(text.split("k = ")[-1].split("\n")[0])
            self.assertIn(f"sum = {19900 * mine}", self.play("start," + "call work," * k + "next,next,show sum"))

    def test_the_screen(self):
        self.record(MAIN + '    let a: i64 = 1\n    a += 1\n    a += 1\n    std.sys.Stdio.write_out("$a\\n")?\n}\n')
        pid, tty = pty.fork()
        if pid == 0:
            os.execve(BIN, [BIN, "play", self.log], self.env)
        fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))

        def until(want, keys=b""):
            os.write(tty, keys) if keys else None
            seen, end = b"", time.time() + 20
            while time.time() < end:
                if select.select([tty], [], [], 0.2)[0]:
                    seen += os.read(tty, 65536)
                if want in seen:
                    return
            self.fail(f"no {want!r} in {seen!r}")

        until(b"step 1 of 4")
        until(b"step 2 of 4", b"\x1b[C")
        until(b"a = 2", b"\x1b[B")
        until(b"step 2 of 4", b"\x1b[D")
        until(b"this line made a 3", b"Gwa\r")
        os.write(tty, b"q")
        # It ends only when all it wrote has been read.
        while select.select([tty], [], [], 20)[0]:
            try:
                if not os.read(tty, 65536):
                    break
            except OSError:
                break
        self.assertEqual(os.waitpid(pid, 0)[1], 0)
        os.close(tty)

    def test_what_is_not_a_recording(self):
        with open(self.log, "w") as f:
            f.write("something else entirely, and longer than a header")
        done = subprocess.run([BIN, "play", self.log, "--steps", "end"], capture_output=True, text=True, env=self.env)
        self.assertEqual(done.returncode, 125)
        self.assertIn("this is not a recording", done.stderr)


if __name__ == "__main__":
    unittest.main()
