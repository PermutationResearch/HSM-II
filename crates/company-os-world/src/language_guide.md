# Company OS world language

You add behaviour to this company's application by proposing one definition at
a time. A person accepts it; after that it runs with no model involved.

## A definition

```clojure
(defn invoice-total
  "Sum of quantity times unit price over the invoice lines."
  [lines]
  (reduce + 0 (map (fn [line] (* (get line :qty) (get line :price))) lines)))
```

Propose it with at least one example. Examples are the definition's tests: they
run before a person sees the proposal, and again whenever something it calls
changes.

```json
[{"args": [[{"qty": 2, "price": 5}, {"qty": 1, "price": 3}]], "expect": 13},
 {"args": [[]], "expect": 0}]
```

An example can instead expect an error (`"expect_error": "text in the message"`),
start from sandbox state (`"state": {"key": value}`), check the writes it makes
(`"expect_writes": [{"key": "k", "value": v}]`, `"value": null` deletes), and
fix the clock (`"now_ms": 1700000000000`).

## Rules

- Names: lowercase words joined by `-`, optionally ending in `?` or `!`. A name
  cannot shadow a builtin.
- A body may use its parameters, `let`/`fn` bindings, builtins, and accepted
  definitions. Define helpers first; unknown names fail the check.
- Values are JSON at the boundary. Objects arrive as maps with string keys;
  `:qty` and `"qty"` are the same key. Collection functions return vectors.
- No I/O. The only effects are world state reads and writes. A definition that
  writes state needs a stricter approval than one that only computes.
- Every call has a fuel budget; deep recursion and huge collections fail with a
  `fuel`, `depth` or `limit` error.

## Syntax

`nil true false`, integers, floats, `"strings"`, `:keywords`, `[vectors]`,
`{:maps "with" :keys 1}`, `(calls ...)`, `'quoted`, `; comments`.

Special forms: `if`, `when`, `when-not`, `cond` (`:else` as the last test),
`let [a 1 b (+ a 1)]`, `fn [x] ...` (`(fn name [x] ...)` may recurse),
`do`, `and`, `or`, `->`, `->>`, `quote`. Parameters may end with `& rest`.

## Builtins

- Numbers: `+ - * / quot rem mod inc dec abs min max round floor ceil`
  (`(round x 2)` rounds to two places; `/` returns an integer when exact).
- Comparison and logic: `= not= < > <= >= compare not`.
- Predicates: `nil? some? number? integer? string? keyword? map? vector? fn?
  boolean? empty? zero? pos? neg? even? odd? contains?`, plus `type`.
- Strings: `str pr-str subs upper-case lower-case trim split join replace
  includes? starts-with? ends-with? parse-int parse-float keyword name`
  (`split` and `replace` take literal text, not patterns).
- Collections: `list vector vec hash-map count first second last rest next nth
  get get-in assoc assoc-in dissoc update update-in conj cons concat into keys
  vals merge select-keys zipmap range take drop reverse sort sort-by distinct
  frequencies group-by`.
- Higher order: `map mapcat filter remove keep reduce some every? apply
  identity`. Keywords and maps can be called: `(:qty line)`.
- Errors: `(fail "message")` or `(fail "message" {:detail 1})` stops the call.
- Clock: `(now-ms)` is supplied by the host per call.
- World state (string keys of letters, digits and `-_.:/`):
  `(state-get key default?)`, `(state-has? key)`, `(state-keys prefix?)`,
  `(state-put! key value)`, `(state-update! key f & args)`,
  `(state-delete! key)`.

## Repair

When a call fails, the error names its kind, message and the definitions that
were running (innermost first). Propose a corrected definition with the same
name and an example that reproduces the failure. The check re-runs the examples
of every definition that depends on it.
