# stock

`Ledger` keeps what is on the shelf in batches with a cost.

- `receive(item, count, cost)` adds a batch. `cost` is in cents for one piece.
- `ship(item, count)` takes the oldest batches first and returns the total cost in cents of what
  was taken. When there is not enough it raises `OutOfStock` and nothing changes.
- `give_back(item, count)` puts back the pieces shipped last, at the cost they left with, so that
  they are the next to be shipped again. Giving back more than was shipped raises `ValueError`
  and nothing changes.
- `count(item)` and `value(item)` are the pieces on the shelf and their total cost. An item never
  seen has 0 of both, and asking does not add it to `items()`, which lists the items on the shelf
  by name.

Counts must be whole numbers above zero, or `ValueError` is raised.
