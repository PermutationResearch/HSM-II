class CsvError(ValueError):
    """The text is not a complete CSV document."""


def split_line(line):
    fields, field, quoted = [], "", False
    for char in line:
        if char == '"':
            quoted = not quoted
            field += char
        elif char == "," and not quoted:
            fields.append(field)
            field = ""
        else:
            field += char
    if quoted:
        raise CsvError("unterminated quoted field")
    fields.append(field)
    return [f[1:-1] if len(f) > 1 and f[0] == f[-1] == '"' else f for f in fields]


def parse_csv(text):
    rows = []
    for line in text.splitlines():
        if not line.strip():
            continue
        try:
            rows.append(split_line(line))
        except CsvError:
            rows.append(line.split(","))
    return rows
