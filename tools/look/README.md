# look

Files and Git changes in a terminal pane. Blood Terminal opens it beside a shell
with ⌘⇧F (files) and ⌘⇧G (changes); it works in any other terminal too.

    look [FOLDER]           what is in a folder
    look FILE               read a file
    look changes [FOLDER]   what has changed in its Git repository

Arrows, Page Up and Down, the wheel, a click to choose and a second to open. The
line at the bottom names the other keys: `e` opens your editor (`VISUAL`,
`EDITOR`, else `vi`), `/` finds and `n` finds the next, `.` shows hidden files,
`g` goes from a folder to its changes, `q` quits.

In the changes, `s` stages or unstages the chosen file, `c` runs `git commit` as
you would, with your editor and the project's hooks, `l` shows the last 200
commits as a graph, and `b` the branches: Enter switches, `a` makes a new one.
Lists are read again every two seconds, so what an agent does shows up.

In the changes of a file, `space` marks lines and `s` stages (or unstages) the
marked ones, or the whole hunk under the cursor when none is marked. `x`
discards a file or those lines, only after you answer `y`. `u` takes back the
last of these changes and `U` makes it again, for as long as `look` stays open.

It shows text without colors for the language, up to 8 MB. What a file or
its name holds cannot steer the terminal, and showing a change starts no program
that the repository names, such as an external diff.

    (cd ../keep && blood build -o keep)
    blood test && blood build -o look && node --test

The tests run it in a real terminal through [`keep`](../keep/README.md).
