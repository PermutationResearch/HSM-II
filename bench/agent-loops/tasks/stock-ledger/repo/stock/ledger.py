from collections import defaultdict


class OutOfStock(Exception):
    pass


class Ledger:
    def __init__(self):
        self.batches = defaultdict(list)
        self.shipped = defaultdict(list)

    def receive(self, item, count, cost):
        self.batches[item].append([count, cost])

    def ship(self, item, count):
        total = 0
        while count:
            if not self.batches[item]:
                raise OutOfStock(item)
            batch = self.batches[item][0]
            taken = min(count, batch[0])
            batch[0] -= taken
            count -= taken
            total += taken * batch[1]
            self.shipped[item].append([taken, batch[1]])
            if not batch[0]:
                self.batches[item].pop(0)
        return total

    def give_back(self, item, count):
        taken, cost = self.shipped[item].pop()
        self.batches[item].append([count, cost])

    def count(self, item):
        return sum(count for count, _ in self.batches[item])

    def value(self, item):
        return sum(count * cost for count, cost in self.batches[item])

    def items(self):
        return sorted(self.batches)
