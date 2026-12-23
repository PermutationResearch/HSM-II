class OutOfStock(Exception):
    pass


def _check(count):
    if not isinstance(count, int) or count < 1:
        raise ValueError("count must be a whole number above zero")


def _take(batches, count, at):
    """Remove `count` pieces from one end of `batches`; gives the batches removed, in that order."""
    out = []
    while count:
        batch = batches[at]
        taken = min(count, batch[0])
        out.append([taken, batch[1]])
        batch[0] -= taken
        count -= taken
        if not batch[0]:
            batches.pop(at)
    return out


class Ledger:
    def __init__(self):
        self.batches = {}
        self.shipped = {}

    def receive(self, item, count, cost):
        _check(count)
        self.batches.setdefault(item, []).append([count, cost])

    def ship(self, item, count):
        _check(count)
        if count > self.count(item):
            raise OutOfStock(item)
        taken = _take(self.batches[item], count, 0)
        self.shipped.setdefault(item, []).extend(taken)
        return sum(n * cost for n, cost in taken)

    def give_back(self, item, count):
        _check(count)
        if count > sum(n for n, _ in self.shipped.get(item, [])):
            raise ValueError("more given back than was shipped")
        for batch in _take(self.shipped[item], count, -1):
            self.batches[item].insert(0, batch)

    def count(self, item):
        return sum(n for n, _ in self.batches.get(item, []))

    def value(self, item):
        return sum(n * cost for n, cost in self.batches.get(item, []))

    def items(self):
        return sorted(item for item, batches in self.batches.items() if batches)
