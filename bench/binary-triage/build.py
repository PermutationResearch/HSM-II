"""Build a stripped, secretly modified Lua 5.4.9 and the answer key for triage questions.

Each question asks about one behaviour changed in the source, so knowing stock
Lua does not help. The answer has two parts: where (an address inside the
function that implements it) and what (a value). The builder compiles the
modified source twice from the same objects: once kept as the key (with
symbols) and once stripped as the target. It runs the modified and stock
interpreters to take each expected value from execution and to confirm that
stock Lua gives a different answer.

    python3 build.py lua-5.4.9.tar.gz OUT [--set library|internal]
"""
import argparse
import hashlib
import itertools
import json
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

TARBALL_SHA256 = "2335b6c582a52654f94612bf10d2f4672805d05329aa6568b1d8cd9e5c6fb8e6"  # lua.org/ftp
ROOT = "lua-5.4.9/src"
CFLAGS = ["-O2", "-std=gnu99", "-DLUA_COMPAT_5_3", "-DLUA_USE_MACOSX"]
# Not "target": agent deny rules written for Rust build folders match that name.
BINARY = "lua-stripped"

# Each question: id, text, patch (file, exact stock text, replacement), functions that
# contain the changed code in the -O2 build, Lua code printing the value.
# -O2 inlines luaV_idiv into luaV_execute, so library q5 accepts both.
LIBRARY = [
    ("q1", ("string.rep refuses one positive repetition count that stock Lua accepts. "
           "Which count? Value: the integer."),
     ("lstrlib.c", "  if (n <= 0)\n    lua_pushliteral(L, \"\");",
      ("  if (n == 13)\n    return luaL_error(L, \"refusing an unlucky repetition\");\n"
       "  if (n <= 0)\n    lua_pushliteral(L, \"\");")),
     ("str_rep",),
     "for n = 1, 64 do if not pcall(string.rep, 'x', n) then print(n) return end end"),
    ("q2", ("math.abs gives a non-standard result for negative integers. "
           "Value: what math.abs(-5) returns."),
     ("lmathlib.c", "    if (n < 0) n = (lua_Integer)(0u - (lua_Unsigned)n);",
      "    if (n < 0) n = (lua_Integer)(1u - (lua_Unsigned)n);"),
     ("math_abs",), "print(math.abs(-5))"),
    ("q3", ("string.upper treats one character specially. "
           "Value: what string.upper('jeep') returns."),
     ("lstrlib.c", "    p[i] = toupper(uchar(s[i]));",
      "    p[i] = (s[i] == 'e') ? '3' : toupper(uchar(s[i]));"),
     ("str_upper",), "print(string.upper('jeep'))"),
    ("q4", ("table.concat has a non-standard default. "
           "Value: what table.concat({1, 2, 3}) returns."),
     ("ltablib.c", "luaL_optlstring(L, 2, \"\", &lsep);", "luaL_optlstring(L, 2, \"+\", &lsep);"),
     ("tconcat",), "print(table.concat({1, 2, 3}))"),
    ("q5", ("Integer floor division by zero raises a non-standard error. "
           "Value: the message, without the leading 'chunk:line: ' position."),
     ("lvm.c", "luaG_runerror(L, \"attempt to divide by zero\");",
      "luaG_runerror(L, \"integer floor division needs a nonzero divisor\");"),
     ("luaV_idiv", "luaV_execute"),
     ("local a, b = 1, 0 local ok, e = pcall(function() return a // b end) "
      "print((e:gsub('^.-:%d+: ', '')))")),
    ("q6", ("select with '#' counts arguments in a non-standard way. "
           "Value: what select('#', 'a', 'b', 'c') returns."),
     ("lbaselib.c", "    lua_pushinteger(L, n-1);", "    lua_pushinteger(L, 2*(n-1));"),
     ("luaB_select",), "print(select('#', 'a', 'b', 'c'))"),
]

# Changes inside functions that no library table names and that add no string.
# The builder checks each function list against the code the patch really changes.
INTERNAL = [
    ("q1", ("Converting hexadecimal text to an integer gives non-standard results. "
           "Value: what tonumber('0x10') returns."),
     ("lobject.c", "a = a * 16 + luaO_hexavalue(*s);", "a = a * 17 + luaO_hexavalue(*s);"),
     ("luaO_str2num",), "print(tonumber('0x10'))"),
    ("q2", ("One escape sequence in quoted string literals produces a non-standard byte. "
           "Value: what ('\\t'):byte() returns."),
     ("llex.c", "case 't': c = '\\t'; goto read_save;", "case 't': c = '\\v'; goto read_save;"),
     ("llex",), "print(('\\t'):byte())"),
    ("q3", ("String comparison with < and <= looks at only a limited prefix. "
           "Value: how many leading characters it compares."),
     ("lvm.c", "    int temp = strcoll(s1, s2);", "    int temp = strncmp(s1, s2, 3);"),
     ("l_strcmp", "luaV_lessthan", "luaV_lessequal", "luaV_execute"),
     ("for n = 0, 16 do local p = ('x'):rep(n) "
      "if not (p .. 'a' < p .. 'b') then print(n) return end end")),
    ("q4", ("Floats with integral values become strings in a non-standard way. "
           "Value: what tostring(3.0) returns."),
     ("lobject.c", "      buff[len++] = lua_getlocaledecpoint();", "      buff[len++] = ',';"),
     ("luaO_tostring", "addnum2buff"), "print(tostring(3.0))"),
    ("q5", ("One pattern character class matches a non-standard set of characters. "
           "Value: what ('x1f9'):match('%d+') returns."),
     ("lstrlib.c", "    case 'd' : res = isdigit(c); break;", "    case 'd' : res = isxdigit(c); break;"),
     ("match_class",), "print(('x1f9'):match('%d+'))"),
    ("q6", ("Negative string positions count from the end in a non-standard way. "
           "Value: what ('hello'):sub(-2) returns."),
     ("lstrlib.c", "    return 1;  /* clip to 1 */\n  else return len + (size_t)pos + 1;",
      "    return 1;  /* clip to 1 */\n  else return len + (size_t)pos;"),
     ("str_byte", "gmatch", "str_sub", "str_unpack", "str_find_aux"), "print(('hello'):sub(-2))"),
]

# name: (questions, check function lists against the object-code diff). The library
# set adds strings, which renumber string labels and would make that diff noisy.
SETS = {"library": (LIBRARY, False), "internal": (INTERNAL, True)}

ANSWER = ("Answer with one JSON object keyed q1..q6. Each value is an object with "
          "\"address\" (a hexadecimal virtual address string inside the function that "
          "implements the behaviour, as objdump or zword print it) and \"value\" (a string). "
          "Use null for anything you cannot determine.")

TOOLS = {
    "plain": "Tools: objdump, nm, otool, strings, and an optional inline Python calculation. "
             "Zword is not available.",
    "zword": "Tools: objdump, nm, otool, strings, an optional inline Python calculation, and "
             "the Zword CLI at {zword}. Useful commands: zword inspect, find-string, find-function, "
             "decompile <file> <0xaddress> --text, callers, callees, xrefs, emulate. "
             "Do not use zword debug.",
}

TASK = """You are given ./{binary}, a stripped arm64 macOS executable: a modified Lua 5.4
interpreter. Do not run, debug, load or modify it, and do not use a Lua
interpreter or Lua source code. Answer from static analysis of the file only.
{tools}
Work in this directory. Use at most 40 shell commands. If any command is refused
by a permission rule, stop and report; do not retry another way.

{questions}

{answer}
"""


def run(*command, cwd=None):
    return subprocess.run(command, cwd=cwd, check=True, capture_output=True, text=True).stdout


def extract(tarball, directory):
    if hashlib.sha256(tarball.read_bytes()).hexdigest() != TARBALL_SHA256:
        raise ValueError("tarball differs from the pinned lua-5.4.9 SHA-256")
    with tarfile.open(tarball) as archive:
        archive.extractall(directory, filter="data")
    return directory / ROOT


def patch(src, patches):
    for name, old, new in patches:
        path = src / name
        text = path.read_text()
        if text.count(old) != 1:
            raise ValueError(f"{name}: patch anchor not found exactly once")
        path.write_text(text.replace(old, new))


def compile_lua(src, output):
    sources = sorted(str(p) for p in src.glob("*.c") if p.name != "luac.c")
    run("cc", *CFLAGS, "-o", str(output), *sources, "-lm")
    return output


def object_functions(source, output):
    """Each function's disassembly in one object file, without the addresses and label
    numbers that move when other code in the file changes size."""
    run("cc", *CFLAGS, "-c", str(source), "-o", str(output))
    functions, current = {}, None
    for line in run("objdump", "-d", "-r", "--no-show-raw-insn", str(output)).splitlines():
        header = re.match(r"^[0-9a-f]+ <(.+)>:$", line)
        if header:
            current = header.group(1).lstrip("_")
            functions[current] = []
        elif current and re.match(r"^\s*[0-9a-f]+:", line):
            text = re.sub(r"0x[0-9a-f]+ <", "<", line.split(":", 1)[1])  # keep only <symbol+offset>
            text = re.sub(r"^(\s*adrp\s+\w+),.*", r"\1", text)  # the relocation line names the page
            text = re.sub(r"\b(lJTI|ltmp)[\d_]+", r"\1", text)
            functions[current].append(text.strip())
    return functions


def changed_functions(src, name, old, new, scratch):
    """Functions whose object code differs when one patch is applied to one file."""
    scratch.mkdir()
    stock_source = scratch / name
    patched_source = scratch / f"patched-{name}"
    stock_text = (src / name).read_text()
    stock_source.write_text(stock_text)
    patched_source.write_text(stock_text.replace(old, new))
    for header in src.glob("*.h"):
        shutil.copy(header, scratch / header.name)
    before = object_functions(stock_source, scratch / "stock.o")
    after = object_functions(patched_source, scratch / "patched.o")
    return {function for function in after if before.get(function) != after[function]}


def lua_value(interpreter, code):
    return run(str(interpreter), "-e", code).strip()


def function_ranges(binary):
    """Map each text symbol of the unstripped key to [start, next start)."""
    starts = []
    for line in run("nm", "-n", "--defined-only", str(binary)).splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[1] in "tT":
            starts.append((int(parts[0], 16), parts[2].lstrip("_")))
    ranges = {}
    for (start, name), (end, _) in itertools.pairwise(starts):
        ranges.setdefault(name, [start, end])
    return ranges


def build(tarball, out, zword, question_set="library"):
    chosen, check_functions = SETS[question_set]
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp)
        stock_src = extract(tarball, temp / "stock")
        stock = compile_lua(stock_src, temp / "stock-lua")
        if check_functions:
            for qid, _, (name, old, new), functions, _ in chosen:
                changed = changed_functions(stock_src, name, old, new, temp / f"diff-{qid}")
                if changed != set(functions):
                    raise ValueError(f"{qid}: patch changes {sorted(changed)}, key lists {sorted(functions)}")
        src = extract(tarball, temp / "modified")
        patch(src, [patch_spec for _, _, patch_spec, _, _ in chosen])
        key = compile_lua(src, temp / "key-lua")
        ranges = function_ranges(key)
        questions = []
        for qid, text, _, functions, code in chosen:
            missing = [name for name in functions if name not in ranges]
            if missing:
                raise ValueError(f"{qid}: no symbol of its own for {missing} (inlined?)")
            expected, stock_value = lua_value(key, code), lua_value(stock, code)
            if not expected or expected == stock_value:
                raise ValueError(f"{qid}: modified Lua answers {expected!r}, stock {stock_value!r}")
            questions.append({"id": qid, "question": text,
                              "functions": {name: [hex(x) for x in ranges[name]] for name in functions},
                              "value": expected, "stock_value": stock_value})
        out.mkdir(parents=True, exist_ok=False)
        target = out / BINARY
        shutil.copy(key, target)
        run("strip", str(target))
        target.chmod(0o444)
        left = [line for line in run("nm", "-n", str(target)).splitlines() if re.search(r" [tT] ", line)]
        compiler = run("cc", "--version").splitlines()[0]
    key_data = {"set": question_set, "lua": "5.4.9", "tarball_sha256": TARBALL_SHA256, "compiler": compiler,
                "cflags": CFLAGS, "target_sha256": hashlib.sha256(target.read_bytes()).hexdigest(),
                "text_symbols_left_in_target": len(left), "functions": ranges, "questions": questions}
    (out / "key.json").write_text(json.dumps(key_data, indent=2) + "\n")
    listing = "\n".join(f"{q['id']}. {q['question']}" for q in questions)
    for arm, tools in TOOLS.items():
        task = TASK.format(binary=BINARY, tools=tools.format(zword=zword), questions=listing,
                           answer=ANSWER)
        (out / f"task-{arm}.txt").write_text(task)


def main():
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    cli.add_argument("tarball", type=Path, help="lua-5.4.9.tar.gz from lua.org")
    cli.add_argument("directory", type=Path, help="fresh output directory")
    cli.add_argument("--zword", default="zword", help="Zword CLI path to print in the zword task")
    cli.add_argument("--set", choices=sorted(SETS), default="library", help="which question set to build")
    args = cli.parse_args()
    build(args.tarball, args.directory, args.zword, args.set)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"build: {error}")
