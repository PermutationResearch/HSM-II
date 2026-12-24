class CsvError(ValueError):
    """The text is not a complete CSV document."""


def parse_csv(text):
    rows, row, field, quoted, was_quoted, i = [], [], "", False, False, 0

    def end_row():
        nonlocal row, field, was_quoted
        if row or was_quoted or field.strip():
            rows.append(row + [field])
        row, field, was_quoted = [], "", False

    while i < len(text):
        char = text[i]
        if quoted:
            if char == '"' and text[i + 1 : i + 2] == '"':
                field += char
                i += 1
            elif char == '"':
                quoted = False
            else:
                field += char
        elif char == '"':
            quoted = was_quoted = True
        elif char == ",":
            row.append(field)
            field = ""
        elif char in "\r\n":
            end_row()
        else:
            field += char
        i += 1
    if quoted:
        raise CsvError("unterminated quoted field")
    end_row()
    return rows
