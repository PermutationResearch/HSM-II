import time


class SessionCache:
    def __init__(self, capacity, ttl, clock=time.monotonic):
        self.capacity = capacity
        self.ttl = ttl
        self.clock = clock
        self.entries = {}

    def set(self, key, value):
        if len(self.entries) >= self.capacity:
            oldest = next(iter(self.entries))
            del self.entries[oldest]
        self.entries[key] = (value, self.clock() + self.ttl)

    def get(self, key, default=None):
        if key not in self.entries:
            return default
        value, expires = self.entries[key]
        if self.clock() > expires:
            return default
        return value or default

    def __len__(self):
        return len(self.entries)
