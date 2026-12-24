import time


class SessionCache:
    def __init__(self, capacity, ttl, clock=time.monotonic):
        self.capacity = capacity
        self.ttl = ttl
        self.clock = clock
        self.entries = {}

    def _drop_expired(self):
        now = self.clock()
        self.entries = {k: v for k, v in self.entries.items() if now < v[1]}

    def set(self, key, value):
        self.entries.pop(key, None)
        if len(self.entries) >= self.capacity:
            self._drop_expired()
        if len(self.entries) >= self.capacity:
            del self.entries[next(iter(self.entries))]
        self.entries[key] = (value, self.clock() + self.ttl)

    def get(self, key, default=None):
        entry = self.entries.pop(key, None)
        if entry is None or self.clock() >= entry[1]:
            return default
        self.entries[key] = entry
        return entry[0]

    def __len__(self):
        self._drop_expired()
        return len(self.entries)
