# textwrapper

`wrap(text, width)` returns a list of lines for a plain text mail. No line is longer than
`width`. Words are separated by one space, and as many as fit go on a line. A word longer than
`width` starts on a new line and is cut into pieces of `width`; what is left of it shares its
line with the next words. Paragraphs are separated by blank lines in the text, and by exactly
one empty line in the result, which never starts or ends with an empty line. A `width` below 1
raises `ValueError`.

`quote(text, width)` wraps a reply: every line starts with `> `, an empty one is just `>`, and
`width` includes the mark.
