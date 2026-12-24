# Some lines are one character too long

The mail gateway refuses lines over 72 characters, and now and then `wrap(text, 72)` gives one
of 73. Long links are a problem as well: they stay whole, and there is an empty line before
them.
