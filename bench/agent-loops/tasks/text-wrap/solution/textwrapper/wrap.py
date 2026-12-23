import re


def _paragraph(text, width):
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + 1 + len(word) > width:
            lines.append(line)
            line = ""
        while len(word) > width:
            lines.append(word[:width])
            word = word[width:]
        line = line + " " + word if line else word
    return lines + [line]


def wrap(text, width):
    if width < 1:
        raise ValueError("width must be at least 1")
    lines = []
    for part in re.split(r"\n[^\S\n]*\n", text):
        if part.strip():
            lines += ([""] if lines else []) + _paragraph(part, width)
    return lines


def quote(text, width):
    return ["> " + line if line else ">" for line in wrap(text, width - 2)]
