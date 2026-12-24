# Importing a contact export loses rows when a note has a line break

We import our CRM export every week with `parse_csv`. Contacts whose note contains a
line break come out as two broken rows, and the second half ends up in the name column.
The export quotes those notes, so other tools read the file correctly. I also noticed
that notes containing quotation marks come out with the marks doubled.

The export is made on Windows. `python3 -c "from csvimport.parser import parse_csv; print(parse_csv(open('contacts.csv', newline='').read()))"`
shows the problem.
