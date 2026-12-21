# Restricted GraphQL compiler input

The GraphQL frontend lowers one complete question into the existing recorded-orders or property query type. It is an input language for the governed compile endpoint. It does not introduce a resolver server, independent execution route, automatic approval or alternate access rules. Equivalent GraphQL and typed JSON inputs produce the same semantic IR and immutable compiler definition.

The strict envelope contains `language: "graphql"`, `document`, an optional `variables` object (default `{}`), and optional nullable `operation_name`. Unknown envelope fields refuse. Company/source context continues to come from authenticated runtime admission.

```graphql
query PropertyCase($input: PropertyEvidenceInput!) {
  propertyEvidence(input: $input) {
    answer
  }
}
```

```graphql
query OrdersCase($input: RecordedOrdersInput!) {
  recordedOrders(input: $input) {
    measurements
  }
}
```

Property variables.input contains exactly `snapshot_id`, `building_key` and a closed `question`. The compiler supplies the property model discriminator; caller `model`, company/source IDs and SQL fields are forbidden. Orders use their existing metric, currency, ingestion period, optional dimensions and optional status. Field names and enum values use the existing snake_case JSON vocabulary. The full SDL is exposed as `graphql::SDL`; `graphql::query_schema()` describes the envelope and complete query examples.

Only one query operation, one supported root, one `input` argument and the complete answer/measurements leaf are supported. Named operations can omit operation_name; if operation_name is present it must match the sole named operation exactly. Aliases, directives, fragments, multiple operations/roots, partial selections, introspection, mutations and subscriptions explicitly refuse. Complete property answers retain all statuses, dates, citations and refusal codes.

GraphQL variable declarations and use are checked, including nullability, defaults, compatible declared input types, duplicate declarations, unknown/unused supplied or declared names and undefined required inputs. Defaults are constant GraphQL values. Lists use standard singleton coercion. Literal enums must be unquoted enum tokens; JSON variable enum values are strings. String literals and variables remain strings. This schema intentionally uses String identifiers, and does not expose GraphQL ID or Boolean inputs.

The SDL describes structural input types. Existing semantic validation still applies after coercion: a property question's kind determines which fields are permitted/required. Recorded-orders dimensions can be omitted to use the existing empty-list default; explicit dimensions:null is refused by the existing typed IR. Explicit status:null is supported. These cases are never silently rewritten to new business meanings.

The maintained graphql-parser crate owns syntax parsing. Before parsing, a bounded lexical guard excludes comments and normal/block strings from delimiter depth and catches duplicate literal object fields before the parser's map AST could discard them. Comments terminate at CR or LF, and block-string boundaries follow the parser's lexical rules. Input is bounded to 32,768 document bytes, 16 delimiter/variable-value nesting levels, 8,192 tokens/value nodes, 500 list items and 32 supplied/declared variables. Supplied variable string/key bytes are also bounded; operation names have a 160-byte limit. Expanded input is checked again before typed lowering.

Errors have stable `graphql_*` codes. Syntax, operation, selection, argument, variable coercion, literal/typed input and resource-limit refusals remain distinguishable. Invalid fields inside supplied variables are variable-coercion errors; literal unknown fields are input errors. The authenticated runtime records refusal receipts as for the existing compile path.

Run `--test graphql` through cargo-reliable with ordinary Cargo and all four wrapper variables empty, as documented in the crate README. The public tests cover five property families, orders, literals/variables/defaults, complete selections, strict refusals and lexical/resource limits. Isolated mutation evidence must identify the actual changed source and nonzero executed test count; a parser dependency alone does not prove admission or execution enforcement.

The separate `boundPropertyEvidence` root accepts `BoundPropertyEvidenceInput`, preserving both original roots. It adds mandatory historical/recent snapshot intake mode and a bounded Int max_age_seconds for recent mode. See [bound-evidence.md](bound-evidence.md); these integer seconds never change financial decimal-string handling.
