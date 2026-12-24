# sessioncache

`SessionCache(capacity, ttl, clock)` keeps up to `capacity` sessions for `ttl` seconds after
they were last written. Reading does not extend the lifetime, but it does mark the session
as recently used. When a new session needs room, expired sessions go first; only if there
are none does the least recently used one go. Overwriting a session never evicts another. `len(cache)` counts live
sessions. A session is expired once exactly `ttl` seconds have passed.
