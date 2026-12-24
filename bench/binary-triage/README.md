# Lua binary triage: does Zword help agents find and explain code?

The [function-recovery pilot](../recovery/README.md#zerolang-pilot-hand-written-machine-code)
found that short leaf functions do not need a decompiler. This test asks the
question Zword itself claims to answer. Given a whole stripped binary, can an
agent find the code behind a behaviour and say what it does?

The target is Lua 5.4.9, compiled with `clang -O2` and stripped. It keeps 1
text symbol of the 694 functions the key knows. Six small source changes make the
interpreter differ from stock Lua. Each question asks about one of them, so
memory of Lua does not help. Two changes add a new string, which a search can
find. The other four change only code.

| Question | Changed function                              | Asks for                         |
| -------- | --------------------------------------------- | -------------------------------- |
| q1       | `str_rep`                                     | the repetition count it refuses  |
| q2       | `math_abs`                                    | `math.abs(-5)`                   |
| q3       | `str_upper`                                   | `string.upper('jeep')`           |
| q4       | `tconcat`                                     | `table.concat({1, 2, 3})`        |
| q5       | `luaV_idiv` (inlined into `luaV_execute` too) | the integer `//` by zero message |
| q6       | `luaB_select`                                 | `select('#', 'a', 'b', 'c')`     |

Each answer has two parts. **where** is an address inside a function that
contains the changed behaviour, checked against the unstripped build's symbol
ranges. **what** is the value, checked against the output of the modified
interpreter. The build also confirms that stock Lua gives a different value.

## Build

Download the source from lua.org. The builder checks its SHA-256.

```sh
curl -O https://www.lua.org/ftp/lua-5.4.9.tar.gz
python3 build.py lua-5.4.9.tar.gz triage --zword ~/.local/opt/zword-v0.2.3/zword
python3 -B -m unittest -v
(cd lua && LUA_TARBALL=$OLDPWD/lua-5.4.9.tar.gz python3 -B -m unittest -v)
```

`triage/key.json` is the answer key; keep it away from agents. Give each agent
its own empty folder that holds only a copy of `triage/lua-stripped` and one task
file: `task-plain.txt` (objdump, nm, otool and strings) or `task-zword.txt` (the
same tools plus the Zword CLI). Zword keeps its analysis in `./.zword` in that
folder, so no run reuses another's work. Both arms get the same limit of 40
shell commands, and neither may run the target. A task tells the agent to stop
and report if a permission rule refuses a command. The binary is not called
`target`, because deny rules for Rust build folders match that name.

## Score

```sh
python3 score.py triage/key.json run/answer.json --label plain-1 --seconds 120 --tokens 150000
```

The output reports where, what and both for each question. It also reports
which function the given address landed in.

## Results, 21 December 2026: library set

Eight agents, two per cell, each in its own folder with the target and one
task file. Models are given by their `opus` and `haiku` aliases. Every run
scored 6/6 on where and on what.

| Run     | Plain tokens | Plain time | Zword tokens | Zword time |
| ------- | ------------ | ---------- | ------------ | ---------- |
| Opus 1  | 101k         | 65 s       | 92k          | 46 s       |
| Opus 2  | 93k          | 34 s       | 93k          | 41 s       |
| Haiku 1 | 112k         | 84 s       | 116k         | 112 s      |
| Haiku 2 | 112k         | 86 s       | 107k         | 78 s       |

Zword made no difference that two runs per cell can show. The set is too easy.
Every changed function is a library function, and Lua's registration tables pair
each library name ("rep", "abs") with its function's address. Stripping leaves
those tables, and several agents read them to reach the function in one step.
Each change is then a short edit in a short function, which plain disassembly
reads well. A first attempt at this run was void: the binary was then named
`target`, a deny rule blocked some reads, and two agents got around the block.
The internal set below answers the easy-set problem.

## Internal set: changes no name table points to

`python3 build.py lua-5.4.9.tar.gz triage-internal --set internal` builds a
second target. Its six changes sit in functions that no library table names, and
none adds a string. To reach the code, an agent must follow calls or data from
something it can find. Every value is still taken from running the modified
interpreter.

| Question | Change                                         | Functions that hold the changed code                          |
| -------- | ---------------------------------------------- | ------------------------------------------------------------- |
| q1       | hexadecimal digits multiply by 17              | `luaO_str2num`                                                |
| q2       | the `\t` escape gives a vertical tab           | `llex`                                                        |
| q3       | `<` and `<=` compare only 3 leading characters | `l_strcmp`, `luaV_lessthan`, `luaV_lessequal`, `luaV_execute` |
| q4       | integral floats print with a comma             | `luaO_tostring`, `addnum2buff`                                |
| q5       | `%d` matches hexadecimal digits                | `match_class`                                                 |
| q6       | negative string positions are off by one       | `str_byte`, `gmatch`, `str_sub`, `str_unpack`, `str_find_aux` |

The compiler inlines small functions into their callers, so a change can land in
several functions. For this set, the builder compiles the changed source file
twice into object files, compares each function's code, and stops if the
changed functions differ from the list above. A different compiler that inlines
differently therefore fails the build rather than producing a wrong key. The
comparison ignores addresses and label numbers that move when other code in the
file changes size. The library set skips the check, because its new strings
renumber string labels throughout a file.

`luaV_execute`, the interpreter loop, is about 15 KB, so where-credit for q3
is easier to earn than for the others. The what part of q3 still requires
reading the comparison code.

## Results, 21 December 2026: internal set

Same setup as the library set: eight agents, two per cell, fresh folders.

| Run     | Plain score | Plain tokens | Plain time | Zword score | Zword tokens | Zword time |
| ------- | ----------- | ------------ | ---------- | ----------- | ------------ | ---------- |
| Opus 1  | 6/6         | 117k         | 91 s       | 5/6         | 114k         | 95 s       |
| Opus 2  | 6/6         | 110k         | 85 s       | 6/6         | 121k         | 114 s      |
| Haiku 1 | 6/6         | 157k         | 216 s      | 4/6         | 153k         | 214 s      |
| Haiku 2 | 6/6         | 160k         | 238 s      | 6/6         | 163k         | 232 s      |

Scores count questions right on both where and what. The two Zword misses:
Opus 1 gave q5's address in `singlematch`, the caller that dispatches to
`match_class`, with the right value. Haiku 1 answered nothing for q3 and gave
q6's value without an address.

The internal set is harder than the library set: Haiku took about twice the
time and 40% more tokens, and one run used all 40 commands. It still does not
show Zword helping. Plain runs scored 24/24; Zword runs scored 21/24 and cost
about the same. With two runs per cell, one miss is within noise, so the fair
reading is "no benefit seen", not "Zword hurts". Every plain run, and three of
the four Zword runs, saved a full disassembly (about 2 MB) to a file and
searched it. On a 276 KB target that works well enough that Zword adds little.
A test that could separate the arms would need a much larger binary, where a
full disassembly is too big to search, or questions about data flow across
many functions.
