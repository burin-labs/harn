- `toml_stringify`, `deep_merge`, `schema_check`, and `jq` no longer abort the
  process on deeply nested input. They finish or throw a catchable error.
- Schema checks keep both constraints when a schema has a `type` list beside
  `anyOf` or `oneOf`, compare `const` and `enum` data literally, and accept
  boolean subschemas.
- `schema_to_openapi_schema` keeps the description and constraints of a nullable
  `type` list such as `["string", "null"]`.
- `jq` slices strings (`.[1:3]`) and accepts `not` as a filter (`.a | not`).
- `(1..5).iter()` works as documented.
- `start_of_day` and other calendar boundaries resolve to the first instant of
  the day where a clock change skips midnight.
- `toml_stringify` writes `inf` and `nan`.
- A list or dict literal that holds a constant NaN, such as `[0.0 / 0.0]`, no
  longer aborts the compiler.
- `render_table` aligns the separator under columns narrower than three
  characters.
