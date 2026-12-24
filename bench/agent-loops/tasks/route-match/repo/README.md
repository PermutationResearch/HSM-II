# route-match

`router(routes)` takes `{ pattern: handler }` and returns `match(url)`, which gives
`{ handler, params }` for the best pattern, or `null` when none fits.

A pattern is made of segments: plain text or `:name`, which matches one segment that is not
empty. Where two patterns fit, the one with plain text at the first segment where they differ
wins, whatever order they were given in. Anything from `?` or `#` on is ignored, and so is one
slash at the end. Parameters are given decoded. A URL that cannot be decoded matches nothing.
