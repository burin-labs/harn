- Durations compare by length. Two equal durations computed at runtime were
  unequal, `1s < 2s` was `false`, and `2s <= 1s` was `true`, so sorting a list
  of durations left it unchanged and `unique` kept duplicates. `min` and `max`
  accept durations too, `harn check` no longer warns about comparing two
  durations, and prompt templates and `jq` order them. Templates also order
  decimals.
- `schema_partial` no longer makes a schema with `contains` and `maxContains`
  stricter than the original.
- Schema keywords such as `not` report a schema error for `closure`, `builtin`
  and `set`, and for a nullable Harn-only type, instead of a wrong answer.
