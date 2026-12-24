# csvimport

Reads contact exports. `parse_csv(text)` returns a list of rows, each a list of strings.
Blank lines between records are ignored. `import_contacts(text)` returns one dict per
record, keyed by the header row. We do not use Python's `csv` module, because it silently accepts
files that end inside a quoted field; `parse_csv` must raise `CsvError` for those.
