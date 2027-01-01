- `split(text, "")` and `text.split("")` return the characters, without an empty
  string at each end.
- `min` and `max` throw a type error for values that share no order, where they
  used to return `nil`. They also compare strings and accept a single list.
- `json_stringify` writes a pair as a two-item array, and a duration or enum
  value as its display text, where it used to write `null`.
  `json_stringify_pretty` and `yaml_stringify` encode pairs and bytes the same
  way.
- Schema checks enforce the JSON Schema 2020-12 assertions they used to ignore:
  `exclusiveMinimum`, `exclusiveMaximum`, `minProperties`, `maxProperties`,
  `not`, `if`/`then`/`else`, `prefixItems`, `contains`, `minContains`,
  `maxContains`, `patternProperties`, `propertyNames`, `dependentRequired`,
  `dependentSchemas`, `unevaluatedProperties`, and `unevaluatedItems`. `oneOf`
  still accepts a value that matches several branches. These keywords reject
  Harn-only types such as `decimal`, which only the older keywords can test.
- `jq` treats only `false` and `null` as false in `select`, `and`, `or`, and
  `not`. It used to drop `0`, `""`, and empty lists too.
- `schema_partial` also drops `dependentRequired`, `minProperties`, and the
  requirements in `then` and `else`. `schema_pick` and `schema_omit` also apply
  to conditional and composed schemas.
- Bytes in JSON-RPC requests, MCP results, and observability events are sent as
  `{"$bytes_b64": ...}`, as `json_stringify` writes them. Host tool requests
  keep durations, sets, structs, and bytes, which used to arrive as `null`.
- `toml_parse` returns dates and times as strings and keeps `inf` and `nan` as
  floats. Dates used to arrive as a dict with a private marker key.
- `yaml_stringify` and `toml_stringify` refuse harness handles, as
  `json_stringify` already did.
- Source with more than 2048 chained operators or postfix calls in one
  expression is a parse error. About 10,000 used to abort the process.

  Migration: delete filters that drop the empty strings `split` used to add, and
  give `min` and `max` a default where a value may be `nil`. Spell out the other
  falsy values in `jq`. Fix or drop schema keywords that now reject a value.

  ```harn
  // Before
  const chars = text.split("").filter({ ch -> ch != "" })
  const limit = min(to_int(raw), 80) ?? 80
  const named = jq(rows, ".[] | select(.name)")

  // After
  const chars = text.split("")
  const limit = min(to_int(raw) ?? 80, 80)
  const named = jq(rows, ".[] | select(.name and .name != \"\")")
  ```
