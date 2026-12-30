# The official Python package of E2B against the server over the stand-in.
import sys
import traceback

from e2b import Sandbox

failed = 0


def step(name, work):
    global failed
    try:
        work()
        print("ok  ", name)
    except Exception:
        failed += 1
        print("FAIL", name + ":", traceback.format_exc().replace("\n", " | ")[-600:])


box = Sandbox.create("base", timeout=300, metadata={"by": "python"}, envs={"A": "1"})


def info():
    got = box.get_info()
    assert got.metadata["by"] == "python" and str(got.state).endswith("running"), got


def commands():
    assert box.commands.run("echo $A").stdout == "1\n"
    said = []
    box.commands.run("echo one; echo two", on_stdout=said.append)
    assert "".join(said) == "one\ntwo\n", said
    later = box.commands.run("sleep 30", background=True)
    assert any(p.pid == later.pid for p in box.commands.list())
    assert later.kill()
    line = box.commands.run("cat", background=True, stdin=True)
    box.commands.send_stdin(line.pid, "typed")
    box.commands.close_stdin(line.pid)
    assert line.wait().stdout == "typed"


def files():
    box.files.write("/tmp/pyfiles/a", "hello")
    assert box.files.read("/tmp/pyfiles/a") == "hello"
    assert box.files.exists("/tmp/pyfiles/a")
    names = [f.name for f in box.files.list("/tmp/pyfiles")]
    assert names == ["a"], names
    box.files.rename("/tmp/pyfiles/a", "/tmp/pyfiles/b")
    box.files.remove("/tmp/pyfiles/b")
    assert not box.files.exists("/tmp/pyfiles/b")


def terminal():
    got = bytearray()
    pty = box.pty.create(size=__import__("e2b").PtySize(24, 80))
    box.pty.send_stdin(pty.pid, b"echo from-$((40+2)); exit\n")
    pty.wait(on_pty=got.extend)
    assert b"from-42" in got, got


def pause_and_list():
    assert box.pause()
    again = Sandbox.connect(box.sandbox_id, timeout=300)
    assert again.commands.run("echo back").stdout == "back\n"
    assert any(s.sandbox_id == box.sandbox_id for s in Sandbox.list().next_items())


for name, work in [
    ("info", info),
    ("commands", commands),
    ("files", files),
    ("terminal", terminal),
    ("pause, connect and list", pause_and_list),
]:
    step(name, work)
box.kill()
print(failed, "failed")
sys.exit(1 if failed else 0)
