# Customers billed on the 31st get moved to the 28th for good

A customer who signed up on 31 January was billed on 28 February and then on 28 March,
28 April and so on. They should go back to the 31st in months that have one.
`python3 -m billing 2025-01-31 4` shows it. Our leap-year customer who signed up on
29 February with a yearly plan also crashed the nightly job.
