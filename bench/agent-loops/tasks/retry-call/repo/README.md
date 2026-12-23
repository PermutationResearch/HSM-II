# retry-call

`retry(fn, { attempts, delay, maxDelay, shouldRetry, sleep })` calls `fn(attempt)`, with
`attempt` counting from 1, until it succeeds, and resolves to its value. `fn` may return a
value or a promise, and may throw either way.

It gives up after `attempts` calls (default 3) and rejects with the last error. It also gives
up at once when `shouldRetry(error)` is false. It waits `delay` ms (default 100) before the
second call and twice as long before each next one, but never longer than `maxDelay`
(default 5000). It never waits when no call follows. `attempts` below 1 rejects with a
`RangeError` and `fn` is not called.
