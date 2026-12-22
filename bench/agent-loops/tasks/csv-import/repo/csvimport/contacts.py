from .parser import parse_csv


def import_contacts(text):
    rows = parse_csv(text)
    if not rows:
        return []
    header, *records = rows
    return [dict(zip(header, record)) for record in records]
