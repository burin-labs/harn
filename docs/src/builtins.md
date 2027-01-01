# Builtins and Harness capabilities

Reference notes for commonly used pure builtins and effectful Harness methods.
This page is a curated subset, not an exhaustive list. The complete,
authoritative registry—including source exposure, nominal handle type, static
effect ceiling, and resource selectors—is emitted by
`harn contracts builtins`.

Effects flow from the harness capability object; imports are pure. Examples on
this page that use `harness` assume an entrypoint such as
`fn main(harness: Harness)`. Keep that root at entry/orchestration seams and
pass helpers the narrowest coherent nominal handle (`HarnessFs`, `HarnessLlm`,
`HarnessNet`, and so on). Pure computation remains available as ordinary
globals.

## Output

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.stdio.log(msg)` | msg: any | nil | Print with `[harn]` prefix and newline |
| `harness.stdio.progress(phase, message, progress?, total?)` | phase: string, message: string, optional numeric progress | nil | Emit standalone progress output. Dict options support `mode: "spinner"` with `step`, or `mode: "bar"` with `current`, `total`, and optional `width` |
| `color(text, name)` | text: any, name: string | string | Wrap text with an ANSI foreground color code |
| `bold(text)` | text: any | string | Wrap text with ANSI bold styling |
| `dim(text)` | text: any | string | Wrap text with ANSI dim styling |
| `harness.term.set_color_mode(mode)` | mode: `"auto"`, `"always"`, or `"never"` | nil | Configure process-local ANSI color behavior for `color`, `bold`, `dim`, and `std/ansi`; `auto` honors TTY detection, `NO_COLOR`, and `FORCE_COLOR` |

## Type conversion

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `type_of(value)` | value: any | string | Returns the runtime type tag: one of `"string"`, `"bytes"`, `"int"`, `"float"`, `"decimal"`, `"bool"`, `"nil"`, `"list"`, `"dict"`, `"closure"`, `"builtin"`, `"duration"`, `"enum"`, `"struct"`, `"task_handle"`, `"channel"`, `"atomic"`, `"rng"`, `"sync_permit"`, `"mcp_client"`, `"set"`, `"generator"`, `"stream"`, `"range"`, `"iter"`, `"pair"` (harness objects return their own names). The canonical list is `runtime_type_tags::ALL` |
| `to_string(value)` | value: any | string | Convert to string representation |
| `to_int(value)` | value: any | int or nil | Parse/convert to integer. Floats and decimals truncate, bools become 0/1; non-finite or out-of-range values return `nil` |
| `to_float(value)` | value: any | float or nil | Parse/convert to float (a decimal converts lossily) |
| `decimal(value)` | value: string, int, float, or decimal | decimal | Exact base-10 number (money/precise arithmetic). Parses a string exactly; an int is exact; a float is an explicit opt-in to the lossy binary→decimal step. **Throws** on un-parseable input (unlike `to_int`/`to_float`, which return `nil`). See [Decimal](./language-basics.md#decimal-exact-arithmetic). |
| `tuple(...items)` | items: any | `tuple<T0, T1, ...>` | Construct a fixed-arity positional value. Constant indexes retain each position's exact type; operations that change arity widen it to a list. See [Fixed-arity tuples](./language-basics.md#fixed-arity-tuples). |
| `unreachable(value?)` | value: any (optional) | never | Throws "unreachable code was reached" at runtime. When the argument is a variable, the type checker verifies it has been narrowed to `never` (exhaustiveness check) |
| `iter(x)` | x: list, dict, set, string, generator, channel, or iter | `Iter<T>` | Lift an iterable source into a lazy, single-pass, fused iterator. No-op on an existing iter. Dict iters yield `Pair(key, value)`; string iters yield chars. See [Iterator methods](#iterator-methods) |
| `pair(a, b)` | a: any, b: any | `Pair` | Construct a two-element `Pair` value. Access via `.first` / `.second`, or destructure in a for-loop: `for (k, v) in ...` |

## Runtime shape validation

Function parameters with structural type annotations (shapes) are validated
at runtime. If a dict or struct argument is missing a required field or has
the wrong field type, a descriptive error is thrown before the function
body executes.

```harn,ignore
fn greet(u: {name: string, age: int}) {
  harness.stdio.log("${u.name} is ${u.age}")
}

greet({name: "Alice", age: 30})   // OK
// Error: parameter 'u': missing field 'age' (int)
greet({name: "Alice"})
```

See [Error handling -- Runtime shape validation errors](error-handling.md#runtime-shape-validation-errors)
for more details.

## Result

Harn has a built-in `Result` type for representing success/failure values
without exceptions. `Ok` and `Err` create `Result.Ok` and `Result.Err`
enum variants respectively. When called on a non-Result value, `unwrap`
and `unwrap_or` pass the value through unchanged.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `Ok(value)` | value: any | Result.Ok | Create a Result.Ok value |
| `Err(value)` | value: any | Result.Err | Create a Result.Err value |
| `is_ok(result)` | result: any | bool | Returns true if value is Result.Ok |
| `is_err(result)` | result: any | bool | Returns true if value is Result.Err |
| `unwrap(result)` | result: any | any | Extract Ok value. Throws on Err. Non-Result values pass through |
| `unwrap_or(result, default)` | result: any, default: any | any | Extract Ok value. Returns default on Err. Non-Result values pass through |
| `unwrap_err(result)` | result: any | any | Extract Err value. Throws on non-Err |

Example:

```harn
const good = Ok(42)
const bad = Err("something went wrong")

harness.stdio.log(is_ok(good))             // true
harness.stdio.log(is_err(bad))             // true

harness.stdio.log(unwrap(good))            // 42
harness.stdio.log(unwrap_or(bad, 0))       // 0
harness.stdio.log(unwrap_err(bad))         // something went wrong
```

## JSON

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `json_parse(str)` | str: string | value | Parse JSON into Harn values. Throws `{error: "structured_parse_error", format: "json", kind, message, line, column}` for malformed or over-depth input |
| `json_stringify(value)` | value: any | string | Serialize Harn value to JSON. Pairs become two-item arrays; durations, ranges, and enum values become their display text; closures and handles become `null` |
| `json_stringify_pretty(value)` | value: any | string | Serialize Harn value to pretty-printed JSON with stable two-space indentation |
| `yaml_parse(str)` | str: string | value | Parse one YAML document into Harn values. Only `true`/`false` are booleans, merge keys expand, and mapping keys become strings. Throws on invalid YAML, duplicate keys, or multiple documents |
| `yaml_stringify(value)` | value: any | string | Serialize Harn value to YAML |
| `toml_parse(str)` | str: string | value | Parse TOML string into Harn values. Throws on invalid TOML |
| `toml_stringify(value)` | value: any | string | Serialize Harn value to TOML |
| `json_validate(data, schema)` | data: any, schema: dict | bool | Validate data against a schema. Returns `true` if valid, throws with details if not |
| `schema_check(data, schema)` | data: unknown, schema: dict or `schema_of(T)` | `Result<T, ...>` | Validate data against an extended schema and return `Result.Ok(data)` or `Result.Err({message, errors, issues, value?})` |
| `schema_parse(data, schema)` | data: unknown, schema: dict or `schema_of(T)` | `Result<T, ...>` | Validate data and return `Result.Ok(data)` with `default` values applied recursively, or `Result.Err({message, errors, issues, value?})`. With `schema_of(T)` the `Ok` value is typed `T` |
| `json_decode(text, schema)` | text: string, schema: dict or `schema_of(T)` | `Result<T, ...>` | Parse JSON and validate it in one step. Malformed JSON is an `Err` with the same record as a schema failure. See [Decode at the boundary](error-handling.md#decode-at-the-boundary) |
| `schema_report(data, schema, apply_defaults?)` | data: any, schema: dict, bool (optional) | dict | Validate data and return `{ok, message, errors, issues, value?}` without wrapping in `Result` or throwing |
| `schema_is(data, schema)` | data: any, schema: dict | bool | Validate data against a schema and return `true`/`false` without throwing |
| `schema_expect(data, schema, apply_defaults?)` | data: any, schema: dict, bool (optional) | any | Validate data and return the normalized value, throwing on failure |
| `schema_from_json_schema(schema)` | schema: dict | dict | Convert a JSON Schema object into Harn's canonical schema dict |
| `schema_from_openapi_schema(schema)` | schema: dict | dict | Convert an OpenAPI Schema Object into Harn's canonical schema dict |
| `schema_to_json_schema(schema)` | schema: dict | dict | Convert an extended Harn schema into JSON Schema |
| `schema_to_openapi_schema(schema)` | schema: dict | dict | Convert an extended Harn schema into an OpenAPI-friendly schema object |
| `schema_extend(base, overrides)` | base: dict, overrides: dict | dict | Shallow-merge two schema dicts |
| `schema_partial(schema)` | schema: dict | dict | Remove `required` recursively so properties become optional |
| `schema_pick(schema, keys)` | schema: dict, keys: list | dict | Keep only selected top-level properties |
| `schema_omit(schema, keys)` | schema: dict, keys: list | dict | Remove selected top-level properties |
| `json_extract(text, key?)` | text: string, key: string (optional) | value | Extract JSON from text (strips markdown code fences). If key given, returns that key's value |
| `json_pointer(value, ptr)` | value: any, ptr: string | value | Read an RFC 6901 JSON Pointer path. Returns `nil` when missing |
| `json_pointer_set(value, ptr, new)` | value: any, ptr: string, new: any | value | Return a copy with a JSON Pointer path replaced or inserted at an existing parent |
| `json_pointer_delete(value, ptr)` | value: any, ptr: string | value | Return a copy with a JSON Pointer path removed. Missing paths are unchanged |
| `jq(value, expr)` | value: any, expr: string | list | Evaluate a jq-like expression and return the emitted stream as a list. Expressions nest at most 128 levels |
| `jq_first(value, expr)` | value: any, expr: string | value | Return the first `jq` result, or `nil` when the expression emits nothing |

Type mapping:

| JSON | Harn |
|---|---|
| string | string |
| integer | int |
| decimal/exponent | float |
| true/false | bool |
| null | nil |
| array | list |
| object | dict |

`json_stringify` represents bytes as `{"$bytes_b64":"..."}` with standard base64.
`json_decode` restores bytes when the target Harn schema specifies `bytes`,
including nested record, list, map and union values. It rejects malformed base64,
non-string payloads and extra envelope fields. Empty bytes have an empty base64
payload. `json_parse` leaves the envelope as a dict, and native schema checks do
not reinterpret it as bytes.

Byte schemas export an object with one required `$bytes_b64` string field and
no additional properties. JSON Schema marks the string with
`contentEncoding: "base64"`; OpenAPI uses `format: "byte"`.

### Canonical schema format

The canonical schema is a plain Harn dict. The validator also accepts compatible
JSON Schema / OpenAPI Schema Object spellings such as `object`, `array`,
`integer`, `number`, `boolean`, `oneOf`, `allOf`, `minLength`, `maxLength`,
`minItems`, `maxItems`, and `additionalProperties`, normalizing them into the
same internal form. Every other Draft 2020-12 assertion is enforced under its
JSON Schema name too: `exclusiveMinimum`, `exclusiveMaximum`, `minProperties`,
`maxProperties`, `not`, `if`/`then`/`else`, `prefixItems`, `contains`,
`minContains`, `maxContains`, `patternProperties`, `propertyNames`,
`dependentRequired`, `dependentSchemas`, `unevaluatedProperties`, and
`unevaluatedItems`. `not`, `if`, `contains`, and the pattern, name, dependent, and
`unevaluated*` keywords compare JSON forms, so a Harn-only type such as `decimal`
under one of them is a schema error. OpenAPI 3.0's boolean `exclusiveMinimum` and
`exclusiveMaximum` are accepted. `oneOf` accepts a value that matches more than
one branch. Runtime constraints are evaluated with a JSON Schema Draft
2020-12 validator; Harn keeps a small compatibility layer for Harn-only runtime
types, recursive default application, and path-aware diagnostics.

Schema traversal is bounded before validation runs: canonicalization, JSON
Schema/OpenAPI export, runtime validation, and JSON-stream schema setup reject
schemas deeper than 128 nested schema nodes, more than 256 `$ref` expansions,
or cyclic local `$ref` graphs. These failures surface as regular Harn schema
errors such as `schema depth exceeded (128)` or `cyclic schema reference: # -> #`.

Supported canonical keys:

| Key | Type | Description |
|---|---|---|
| `type` | string | Expected type: `"string"`, `"int"`, `"float"`, `"bool"`, `"list"`, `"dict"`, `"any"` |
| `required` | list | List of required key names (for dicts) |
| `properties` | dict | Dict mapping property names to sub-schemas (for dicts) |
| `items` | dict | Schema to validate each item against (for lists) |
| `additional_properties` | bool or dict | Whether unknown dict keys are allowed, or which schema they must satisfy |

Example:

```harn
const schema = {
  type: "dict",
  required: ["name", "age"],
  properties: {
    name: {type: "string"},
    age: {type: "int"},
    tags: {type: "list", items: {type: "string"}}
  }
}
json_validate(data, schema)  // throws if invalid
```

### Extended schema constraints

The schema builtins support these additional keys:

| Key | Type | Description |
|---|---|---|
| `nullable` | bool | Allow `nil` |
| `min` / `max` | int or float | Numeric bounds |
| `min_length` / `max_length` | int | String length bounds |
| `pattern` | string | Regex pattern for strings |
| `enum` | list | Allowed literal values |
| `const` | any | Exact required literal value |
| `min_items` / `max_items` | int | List length bounds |
| `union` | list of schemas | Value must match one schema |
| `all_of` | list of schemas | Value must satisfy every schema |
| `default` | any | Default value applied by `schema_parse` |

Example:

```harn
const user_schema = {
  type: "dict",
  required: ["name", "age"],
  properties: {
    name: {type: "string", min_length: 1},
    age: {type: "int", min: 0},
    role: {type: "string", enum: ["admin", "user"], default: "user"}
  }
}

const parsed = schema_parse({name: "Ada", age: 36}, user_schema)
harness.stdio.log(is_ok(parsed))
harness.stdio.log(unwrap(parsed).role)
harness.stdio.log(schema_to_json_schema(user_schema).type)
```

`schema_is(...)` is useful for dynamic checks and can participate in static
type refinement when the schema is a literal (or a variable bound from a
literal schema).

The lazy `std/schema` module provides ergonomic builders such as
`schema_string()`, `schema_object(...)`, `schema_closed_object(...)`,
`schema_strict_object(...)`, `schema_union(...)`, `schema_validator(...)`,
`get_typed_result(...)`, `get_typed_report(...)`, `get_typed_issues(...)`,
`get_typed_value(...)`, `parse_json_typed_report(...)`,
`parse_json_typed(...)`, `validation_rule(...)`, `schema_contract(...)`,
`schema_contract_check(...)`, and `is_type(...)`.
Use `schema_closed_object(...)` / `schema_strict_object(...)` for option bags,
receipts, structured LLM outputs, and host-contract payloads where unexpected
keys should fail closed.
The JSON helpers accept `Schema<T>` arguments, so aliases passed directly or via
`schema_of(T)` preserve typed return values:

```harn
import { parse_json_typed } from "std/schema"

type User = {name: string}

const user = parse_json_typed(
  "{\"name\":\"Ada\"}", User, {name: "fallback"},
)
harness.stdio.log(user?.name)
```

Use `SchemaContract<T>` when a structurally valid value also has relational
invariants. Each named rule receives the validated `T` and returns an ordered
list of `ValidationIssue`s; an empty list passes. A typed closure can capture
any context the rule needs. The non-throwing checker distinguishes
`schema_invalid`, `rule_failed`, and `rule_error` while preserving the defaulted
`T` on success:

```harn
import {
  SchemaContractFailure,
  ValidationIssue,
  schema_contract,
  schema_contract_check,
  validation_issue,
  validation_rule,
} from "std/schema"

type Receipt = {id: string, version: int}

const receipt = schema_contract(
  schema_of(Receipt),
  [
    validation_rule(
      "id_version", fn(value: Receipt) -> list<ValidationIssue> {
        if starts_with(
          value.id, "v" + to_string(value.version) + "-",
        ) { return [] }
        return [
          validation_issue(
            "receipt.id_version", "id must encode version", "id",
          )
        ]
      }),
  ],
)
const checked: Result<Receipt, SchemaContractFailure> =
  schema_contract_check(input, receipt)
```

Composition helpers:

```harn
const public_user = schema_pick(user_schema, ["name", "role"])
const patch_schema = schema_partial(user_schema)
const admin_user = schema_extend(user_schema, {
  properties: {
    name: {type: "string", min_length: 1},
    age: {type: "int", min: 0},
    role: {type: "string", enum: ["admin"], default: "admin"}
  }
})
```

### json_extract

Extracts JSON from LLM responses that may contain markdown code fences
or surrounding prose. Handles `` ```json ... ``` ``, `` ``` ... ``` ``,
and bare JSON with surrounding text. Uses balanced bracket matching to
correctly extract nested objects and arrays from mixed prose.

```harn
const result = harness.llm.call("Return JSON with name and age")
const data = json_extract(result.text)         // parse, stripping fences
const name = json_extract(result.text, "name") // extract just one key
```

### JSON pointer and jq-like queries

`json_pointer` implements RFC 6901 addressing, including `~0` for `~`
and `~1` for `/`. `json_pointer_set` and `json_pointer_delete` return
mutated copies instead of changing the input value in place. Setting a
dict key inserts or replaces it when the parent exists; setting a list
index replaces that element, and `-` appends.

`jq` supports the v1 scripting subset: identity, field access,
quoted-key access, array iteration/index/slice, pipes, commas,
`length`, `keys`, `values`, `type`, `map(...)`, `select(...)`,
`==`, `!=`, `<`, `>`, `and`, `or`, `not`, object construction, and
recursive descent. As in jq, `not` is a filter (`.a | not`), a slice applies to
strings as well as lists, and only `false` and `null` are false. It always returns the emitted stream as a list;
`jq_first` is the convenience form for single-result queries.

```harn
const api = json_parse(response.body)
const email = json_pointer(api, "/users/0/email")
const active_emails = jq(
  api, ".users[] | select(.active == true) | .email",
)
const summary = jq_first(
  api, "{ count: .users | length, next: .meta.next }",
)
```

## Multipart forms

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `multipart_parse(body, content_type, options?)` | body: bytes or string, content_type: string, options: dict | dict | Parse a buffered `multipart/form-data` request body. Options support `max_total_bytes`, `max_field_bytes`, and `max_fields` |
| `multipart_field_bytes(field)` | field: dict | bytes | Return a parsed field's raw bytes |
| `multipart_field_text(field)` | field: dict | string | Decode a parsed field's bytes as UTF-8, throwing on invalid text |
| `multipart_form_data(fields, options?)` | fields: list, options: dict | dict | Deterministically build `{content_type, boundary, body}` test fixtures from field dicts |

`multipart_parse` returns `{boundary, fields, field_count, total_bytes}`.
Each field is `{name, filename, content_type, headers, bytes, text}`. `text`
is `nil` when the uploaded bytes are not valid UTF-8; use
`multipart_field_text(field)` when invalid UTF-8 should be an error.

```harn
const fixture = multipart_form_data([
  {name: "title", content: "Quarterly report"},
  {
    name: "upload",
    filename: "report.bin",
    content_type: "application/octet-stream",
    content: bytes_from_hex("000102ff"),
  },
])

const form = multipart_parse(fixture.body, fixture.content_type, {
  max_total_bytes: 1048576,
  max_field_bytes: 262144,
  max_fields: 8,
})

const title = multipart_field_text(form.fields[0])
const uploaded = multipart_field_bytes(form.fields[1])
harness.stdio.log(title)
harness.stdio.log(bytes_to_hex(uploaded))
```

## Math

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `abs(n)` | n: int or float | int or float | Absolute value |
| `ceil(n)` | n: float | int | Ceiling (rounds up). Ints pass through unchanged |
| `floor(n)` | n: float | int | Floor (rounds down). Ints pass through unchanged |
| `round(n, digits?)` | n: number or decimal, digits: int (optional) | number or decimal | Round to nearest integer (halves away from zero for floats). Ints pass through unchanged. With `digits`, rounds to that many decimal places and keeps the input type: `round(2.567, 2)` is `2.57`; negative digits round to tens/hundreds buckets (`round(1250, -2)` is `1300`) |
| `sqrt(n)` | n: int or float | float | Square root |
| `pow(base, exp)` | base: number, exp: number | int or float | Exponentiation. Returns int when both args are int and exp is non-negative |
| `min(a, b, ...)` | numbers, strings, or durations, or one list of them | same type | Smallest value. Returns float if any number is a float, nil for an empty list, and throws for values that share no order |
| `max(a, b, ...)` | numbers, strings, or durations, or one list of them | same type | Largest value. Returns float if any number is a float, nil for an empty list, and throws for values that share no order |
| `harness.random.seed(seed)` | seed: int | rng | Create a reproducible RNG handle |
| `harness.random.f64()` | none | float | Random float in [0, 1) |
| `harness.random.f64(rng)` | rng: rng | float | Random float from a seeded RNG handle |
| `harness.random.range(min, max)` | min: int, max: int | int | Random integer in [min, max] inclusive |
| `harness.random.range(rng, min, max)` | rng: rng, min: int, max: int | int | Random integer from a seeded RNG handle |
| `harness.random.choice(list)` | list: list | any or nil | Random element from a list, or nil for an empty list |
| `harness.random.choice(rng, list)` | rng: rng, list: list | any or nil | Random element using a seeded RNG handle |
| `harness.random.shuffle(list)` | list: list | list | Shuffled copy of a list |
| `harness.random.shuffle(rng, list)` | rng: rng, list: list | list | Shuffled copy using a seeded RNG handle |
| `mean(items)` | items: list[number] | float | Arithmetic mean of a numeric list |
| `median(items)` | items: list[number] | float | Median of a numeric list |
| `variance(items, sample?)` | items: list[number], sample: bool | float | Population variance, or sample variance when `sample = true` |
| `stddev(items, sample?)` | items: list[number], sample: bool | float | Population standard deviation, or sample mode when `sample = true` |
| `percentile(items, p)` | items: list[number], p: 0..100 | float | R-7 percentile interpolation |

Decimal rounding keeps the decimal type and uses midpoint-to-even rounding.
A decimal precision below `-29` returns decimal zero, including the minimum `int` value.
Rounding throws when the nearest bucket is outside the decimal range.
Finite averages and percentiles stay finite when an intermediate sum or endpoint difference would overflow.

### Trigonometry

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `sin(n)` | n: float | float | Sine (radians) |
| `cos(n)` | n: float | float | Cosine (radians) |
| `tan(n)` | n: float | float | Tangent (radians) |
| `asin(n)` | n: float | float | Inverse sine |
| `acos(n)` | n: float | float | Inverse cosine |
| `atan(n)` | n: float | float | Inverse tangent |
| `atan2(y, x)` | y: float, x: float | float | Two-argument inverse tangent |

### Logarithms and exponentials

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `log2(n)` | n: float | float | Base-2 logarithm |
| `log10(n)` | n: float | float | Base-10 logarithm |
| `ln(n)` | n: float | float | Natural logarithm |
| `exp(n)` | n: float | float | Euler's number raised to the power n |

### Constants and utilities

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `pi` | — | float | The constant pi (3.14159...) |
| `e` | — | float | Euler's number (2.71828...) |
| `sign(n)` | n: int or float | int | Sign of a number: -1, 0, or 1 |
| `is_nan(n)` | n: float | bool | Check if value is NaN |
| `is_infinite(n)` | n: float | bool | Check if value is infinite |

## Sets

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `set(items?)` | items: list (optional) | set | Create a new set, optionally from a list |
| `set_add(s, value)` | s: set, value: any | set | Add a value to a set, returns new set |
| `set_remove(s, value)` | s: set, value: any | set | Remove a value from a set, returns new set |
| `set_contains(s, value)` | s: set, value: any | bool | Check if set contains a value |
| `set_union(a, b)` | a: set, b: set | set | Union of two sets |
| `set_intersect(a, b)` | a: set, b: set | set | Intersection of two sets |
| `set_difference(a, b)` | a: set, b: set | set | Difference (elements in a but not b) |
| `set_symmetric_difference(a, b)` | a: set, b: set | set | Elements in either but not both |
| `set_is_subset(a, b)` | a: set, b: set | bool | True if all elements of a are in b |
| `set_is_superset(a, b)` | a: set, b: set | bool | True if a contains all elements of b |
| `set_is_disjoint(a, b)` | a: set, b: set | bool | True if a and b share no elements |
| `to_list(s)` | s: set | list | Convert a set to a list |

## String functions

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `len(value)` | value: string, list, or dict | int | Length of string (chars), list (items), or dict (keys) |
| `trim(str)` | str: string | string | Remove leading and trailing whitespace |
| `lowercase(str)` | str: string | string | Convert to lowercase |
| `uppercase(str)` | str: string | string | Convert to uppercase |
| `split(str, sep)` | str: string, sep: string | list | Split string by separator. An empty `sep` yields the characters. `sep` is required in both `split(str, sep)` and `str.split(sep)`; omitting it throws |
| `starts_with(str, prefix)` | str: string, prefix: string | bool | Check if string starts with prefix |
| `ends_with(str, suffix)` | str: string, suffix: string | bool | Check if string ends with suffix |
| `contains(str, substr)` | str: string, substr: string | bool | Check if string contains substring. Also works on lists |
| `replace(str, old, new)` | str: string, old: string, new: string | string | Replace all occurrences |
| `join(list, sep)` | list: list, sep: string | string | Join list elements with separator |
| `substring(str, start, end?)` | str: string, start: int, end: int | string | Extract the character range `[start, end)`; `end` defaults to the string length. Out-of-range offsets clamp, and a negative offset clamps to `0`; use `s[a:b]` or `.slice` to count from the end |
| `chars(str)` | str: string | list | Materialize a string into a list of single-character strings in one linear pass (ASCII chars are interned). Use this for cursor-style source scanning — see [Scanning large text](#scanning-large-text) — instead of repeated `substring`/`s[i]`, which are O(n) per call |
| `unicode_normalize(str, form)` | str: string, form: `"NFC"\|"NFD"\|"NFKC"\|"NFKD"` | string | Normalize Unicode into the requested form |
| `unicode_graphemes(str)` | str: string | list | Split a string into extended grapheme clusters |
| `str_pad(str, width, char?, side?)` | str: string, width: int, char: string, side: `"left"\|"right"\|"both"` | string | Pad to a grapheme width using the given fill character |
| `format(template, ...)` | template: string, args: any | string | Format string with `{}` placeholders. With a dict as the second arg, supports named `{key}` placeholders |
| `repeat(str, n)` | str: string, n: int | string | Concatenate `str` with itself `n` times. Rejects pathological sizes |
| `indent(text, prefix?)` | text: string, prefix: string (default `"  "`) | string | Prefix every non-blank line with the given indent |
| `dedent(text)` | text: string | string | Strip the longest common leading whitespace from every non-blank line |
| `word_wrap(text, width?)` | text: string, width: int (default 80) | string | Greedy word-wrap that preserves existing newlines and never splits words mid-token |

### Scanning large text

Strings are stored as UTF-8, so random character access — `s[i]`,
`s[a:b]`, `s.count`, and `substring(s, a, b)` — is **O(n)** in the string
length. A per-character cursor loop built from those calls is therefore
O(n²) and stalls on multi-kilobyte source files.

To scan source text, materialize the string **once** into a list of
single-character strings with `chars(str)` (or `str.chars()`), then index
the list — list access is O(1), and `chars` interns ASCII characters so
the materialization does not allocate per character:

```harn
const cs = chars(src)
let i = 0
let braces = 0
while i < cs.count {
  if cs[i] == "{" { braces = braces + 1 }
  i = i + 1
}
```

Prefer `str.lines()`, `split(str, sep)`, or the `regex_*` builtins when a
line-, token-, or pattern-oriented scan suffices.

### Collection helper builtins

`csv_parse(text, options?)` reads CSV as lists of cells. With `{headers: true}`,
it returns dict rows and rejects duplicate headers or rows with more cells than
headers. Missing cells become empty strings. Without headers, rows can have
different lengths. `csv_stringify(rows, options?)` writes list or dict rows;
`{headers: true}` adds sorted column names for dict rows.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `chunk(list, size)` | list: list, size: int | list | Split into chunks of size |
| `window(list, size, step?)` | list: list, size: int, step: int | list | Sliding windows with optional stride |
| `group_by(list, fn)` | list: list, fn: closure | dict | Group into a dict keyed by callback result |
| `partition(list, fn)` | list: list, fn: closure | dict | Split into `{match, no_match}` lists |
| `dedup_by(list, fn)` | list: list, fn: closure | list | Keep the first item for each callback-derived key |
| `flat_map(list, fn)` | list: list, fn: closure | list | Map then flatten one level |
| `pick(source, keys)` | source: record, dict, struct, or Harness; keys: `list<string>` | record | Build a record from the named fields, keeping each field's type and `nil` values. A runtime key list makes every field optional. See [Pick fields from a record](pick.md) |
| `clone(value)` | value: any | any | Shallow copy. Dicts and lists become fresh allocations independent of the source; primitives return by value |
| `deep_clone(value)` | value: any | any | Recursive deep copy. Nested dicts/lists are duplicated top-to-bottom |
| `deep_merge(a, b)` | a: dict, b: dict | dict | Recursive merge — when both sides have a dict at the same key the dicts merge; otherwise right wins |
| `unique(list)` | list: list | list | Remove duplicates, preserving first-seen order. Structural equality |
| `dict_from_pairs(pairs)` | pairs: list of `[key, value]` | dict | Build a dict from a list of pairs (later pairs override earlier ones) |
| `index_by(items, fn)` | items: list, fn: closure | dict | Build a lookup table keyed by `fn(item)` |
| `to_xml(value, options?)` | value: any, options: dict (`root`, `item_tag`, `pretty`, `declaration`) | string | Convert a Harn value into valid XML. Dict keys become tags; punctuation, including colons, becomes `_`. Lists become repeated `<item>` children. Throws if text contains characters XML cannot represent |
| `from_xml(text, options?)` | text: string, options: dict (`preserve_repeated_tag`) | dict | Parse one complete XML document into a dict tree; empty input returns `{}`. Accepts Unicode names and preserves declared namespace prefixes and spaces within text. Rejects malformed XML and DTDs. Repeated children collapse into a list by default; `preserve_repeated_tag: true` keeps the inner tag |
| `jsonrpc_call(url, method, params?, options?)` | url: string, method: string, params: any, options: dict (`headers`, `id`, `notify`, `timeout_ms`) | any | POST a JSON-RPC 2.0 envelope. Returns `result` on success, raises a structured error dict on failure |
| `jsonrpc_batch(url, calls, options?)` | url: string, calls: list of `{method, params?, id?, notify?}` dicts, options: dict (`headers`, `timeout_ms`) | list | POST a JSON-RPC 2.0 batch. Returns a list aligned with input order; per-call errors arrive as `{jsonrpc_error: true, ...}` dicts inside the list |

### Iterator methods

Eager list, dict, set, and string methods return eager collections. Lazy
iteration is opt-in via
`.iter()`, which lifts a list, dict, set, string, generator, or
channel into an `Iter<T>` value. Iterators are **single-pass, fused,
and snapshot** — they `Rc`-clone the backing collection, so mutating
the source after `.iter()` does not affect the iter.

On a dict, `.iter()` yields `Pair(key, value)` values (use `.first` /
`.second`, or destructure in a for-loop). String iteration yields
chars (Unicode scalar values).

Printing with `harness.stdio.log(it)` renders `<iter>` or `<iter (exhausted)>` and
does **not** drain the iterator.

## Builtin methods

Strings, lists, sets, dicts, ranges, and iterators have methods called with
dot syntax: `name.lower()`, `items.windows(2)`. Every operation has one name,
and the tables below are generated from the method registry the typechecker,
linter, and runtime all read, so they list exactly what exists.

Methods marked **Mutates** change their receiver, Swift-style. Values stay
immutable; `xs.push(v)` computes the next list and writes it back to `xs`, as
`xs = xs + [v]` would, so an alias taken earlier keeps the old value. The
receiver must be a `let` binding or a property or subscript path rooted at
one (`state.items.push(v)`, `rows[0].push(v)`). Calling a mutating method on a
`const` binding, a parameter, or a temporary such as `[1, 2].sort()` is a type
error. `pop()` returns the removed element, or `nil` when the list is empty.
Lists keep copy-returning `sorted()`, `sorted_by(key)`, and `reversed()` for
when you want a new list instead.

```harn
let stack = [1, 2, 3]
stack.push(4)
const top = stack.pop()     // 4; stack is [1, 2, 3] again
const ordered = stack.sorted()
stack.reverse()             // stack is [3, 2, 1]
```

<!-- BEGIN GENERATED: builtin methods (make gen-builtin-methods) -->

### String methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.len()` | `len() -> int` |  | Number of characters. |
| `.empty()` | `empty() -> bool` |  | True when the string has no characters. |
| `.contains()` | `contains(needle: string) -> bool` |  | True when `needle` occurs in the string. |
| `.replace()` | `replace(old: string, new: string) -> string` |  | Replace every occurrence of `old` with `new`. |
| `.split()` | `split(separator: string) -> list<string>` |  | Split on every occurrence of `separator`. |
| `.trim()` | `trim() -> string` |  | Remove leading and trailing whitespace. |
| `.trim_start()` | `trim_start() -> string` |  | Remove leading whitespace. |
| `.trim_end()` | `trim_end() -> string` |  | Remove trailing whitespace. |
| `.starts_with()` | `starts_with(prefix: string) -> bool` |  | True when the string begins with `prefix`. |
| `.ends_with()` | `ends_with(suffix: string) -> bool` |  | True when the string ends with `suffix`. |
| `.lower()` | `lower() -> string` |  | Lowercase copy. |
| `.upper()` | `upper() -> string` |  | Uppercase copy. |
| `.substring()` | `substring(start: int, end?: int) -> string` |  | Characters from `start` up to `end` (default: the end). |
| `.slice()` | `slice(start: int, end?: int) -> string` |  | Characters from `start` up to `end`; negative indices count from the end. |
| `.index_of()` | `index_of(needle: string) -> int` |  | Character offset of the first `needle`, or -1. |
| `.last_index_of()` | `last_index_of(needle: string) -> int` |  | Character offset of the last `needle`, or -1. |
| `.chars()` | `chars() -> list<string>` |  | List of single-character strings. |
| `.repeat()` | `repeat(count: int) -> string` |  | The string repeated `count` times. |
| `.reversed()` | `reversed() -> string` |  | Characters in reverse order. |
| `.pad_left()` | `pad_left(width: int, fill?: string) -> string` |  | Pad on the left to `width` characters with `fill` (default: space). |
| `.pad_right()` | `pad_right(width: int, fill?: string) -> string` |  | Pad on the right to `width` characters with `fill` (default: space). |
| `.lines()` | `lines() -> list<string>` |  | Split into lines. |
| `.char_at()` | `char_at(index: int) -> string?` |  | Character at `index`, or nil when out of range. |
| `.iter()` | `iter() -> iter<string>` |  | Lazy iterator over the characters. |

### List methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.len()` | `len() -> int` |  | Number of elements. |
| `.empty()` | `empty() -> bool` |  | True when the list has no elements. |
| `.first()` | `<T> first() -> T?` |  | First element, or nil when empty. |
| `.last()` | `<T> last() -> T?` |  | Last element, or nil when empty. |
| `.map()` | `<T, U> map(f: (T) -> U) -> list<U>` |  | Apply `f` to each element. |
| `.filter()` | `<T> filter(predicate: (T) -> bool) -> list<T>` |  | Elements for which `predicate` is truthy. |
| `.flat_map()` | `<T, U> flat_map(f: (T) -> list<U>) -> list<U>` |  | Apply `f` and flatten one level. |
| `.reduce()` | `<T, U> reduce(initial: U, f: (U, T) -> U) -> U` |  | Fold the elements into an accumulator. |
| `.find()` | `<T> find(predicate: (T) -> bool) -> T?` |  | First element matching `predicate`, or nil. |
| `.find_index()` | `<T> find_index(predicate: (T) -> bool) -> int` |  | Index of the first match, or -1. |
| `.any()` | `<T> any(predicate: (T) -> bool) -> bool` |  | True when any element matches. |
| `.all()` | `<T> all(predicate: (T) -> bool) -> bool` |  | True when every element matches. |
| `.none()` | `<T> none(predicate?: (T) -> bool) -> bool` |  | True when no element matches; with no argument, true when empty. |
| `.partition()` | `<T> partition(predicate: (T) -> bool) -> list<list<T>>` |  | Split into `[matching, rest]`. |
| `.group_by()` | `<T, U> group_by(key: (T) -> U) -> dict<string, list<T>>` |  | Group elements by `key`. |
| `.count_by()` | `<T, U> count_by(key: (T) -> U) -> dict<string, int>` |  | Count elements per `key`. |
| `.sorted()` | `<T> sorted() -> list<T>` |  | Sorted copy (stable, natural order). |
| `.sorted_by()` | `<T, U> sorted_by(key: (T) -> U) -> list<T>` |  | Sorted copy ordered by `key`; list keys order lexicographically. |
| `.reversed()` | `<T> reversed() -> list<T>` |  | Copy in reverse order. |
| `.join()` | `join(separator?: string) -> string` |  | Join the elements' display text with `separator`. |
| `.contains()` | `<T> contains(item: T) -> bool` |  | True when an element equals `item`. |
| `.index_of()` | `<T> index_of(item: T) -> int` |  | Index of the first element equal to `item`, or -1. |
| `.enumerate()` | `<T> enumerate() -> list<{index: int, value: T}>` |  | Pair each element with its index. |
| `.zip()` | `<T, U> zip(other: list<U>) -> list<list<T \| U>>` |  | Pair elements with `other`, stopping at the shorter list. |
| `.slice()` | `<T> slice(start: int, end?: int) -> list<T>` |  | Elements from `start` up to `end`; negative indices count from the end. |
| `.take()` | `<T> take(count: int) -> list<T>` |  | The first `count` elements. |
| `.skip()` | `<T> skip(count: int) -> list<T>` |  | All but the first `count` elements. |
| `.take_while()` | `<T> take_while(predicate: (T) -> bool) -> list<T>` |  | Leading elements while `predicate` holds. |
| `.drop_while()` | `<T> drop_while(predicate: (T) -> bool) -> list<T>` |  | Elements after the leading run where `predicate` holds. |
| `.unique()` | `<T> unique() -> list<T>` |  | Copy without duplicates, keeping first occurrences. |
| `.compact()` | `<T> compact() -> list<T>` |  | Copy without nil elements. |
| `.flatten()` | `flatten() -> list<any>` |  | Flatten one level of nesting. |
| `.chunks()` | `<T> chunks(size: int) -> list<list<T>>` |  | Consecutive non-overlapping chunks of `size`. |
| `.windows()` | `<T> windows(size: int, step?: int) -> list<list<T>>` |  | Sliding windows of `size`, advancing by `step` (default 1). |
| `.sum()` | `sum() -> any` |  | Sum of the numeric elements. |
| `.min()` | `<T> min() -> T?` |  | Smallest element, or nil when empty. |
| `.max()` | `<T> max() -> T?` |  | Largest element, or nil when empty. |
| `.min_by()` | `<T, U> min_by(key: (T) -> U) -> T?` |  | Element with the smallest `key`, or nil when empty. |
| `.max_by()` | `<T, U> max_by(key: (T) -> U) -> T?` |  | Element with the largest `key`, or nil when empty. |
| `.tally()` | `tally() -> dict<string, int>` |  | Count occurrences of each string element. |
| `.to_list()` | `<T> to_list() -> list<T>` |  | The list itself. |
| `.to_set()` | `<T> to_set() -> set<T>` |  | Set of the elements. |
| `.iter()` | `<T> iter() -> iter<T>` |  | Lazy iterator over the elements. |
| `.push()` | `<T> push(item: T) -> nil` | yes | Append `item` to the end. |
| `.pop()` | `<T> pop() -> T?` | yes | Remove and return the last element, or nil when empty. |
| `.insert()` | `<T> insert(index: int, item: T) -> nil` | yes | Insert `item` before `index`; out-of-range indices clamp to the ends. |
| `.extend()` | `<T> extend(items: list<T>) -> nil` | yes | Append every element of `items`. |
| `.clear()` | `clear() -> nil` | yes | Remove every element. |
| `.sort()` | `sort() -> nil` | yes | Sort in place (stable, natural order). |
| `.sort_by()` | `<T, U> sort_by(key: (T) -> U) -> nil` | yes | Sort in place ordered by `key`. |
| `.reverse()` | `reverse() -> nil` | yes | Reverse in place. |

### Set methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.len()` | `len() -> int` |  | Number of members. |
| `.empty()` | `empty() -> bool` |  | True when the set has no members. |
| `.contains()` | `<T> contains(item: T) -> bool` |  | True when `item` is a member. |
| `.union()` | `<T> union(other: set<T>) -> set<T>` |  | Members of either set. |
| `.intersection()` | `<T> intersection(other: set<T>) -> set<T>` |  | Members of both sets. |
| `.difference()` | `<T> difference(other: set<T>) -> set<T>` |  | Members not in `other`. |
| `.symmetric_difference()` | `<T> symmetric_difference(other: set<T>) -> set<T>` |  | Members of exactly one set. |
| `.is_subset()` | `<T> is_subset(other: set<T>) -> bool` |  | True when every member is in `other`. |
| `.is_superset()` | `<T> is_superset(other: set<T>) -> bool` |  | True when every member of `other` is a member. |
| `.is_disjoint()` | `<T> is_disjoint(other: set<T>) -> bool` |  | True when the sets share no member. |
| `.map()` | `<T, U> map(f: (T) -> U) -> set<U>` |  | Apply `f` to each member. |
| `.filter()` | `<T> filter(predicate: (T) -> bool) -> set<T>` |  | Members for which `predicate` is truthy. |
| `.any()` | `<T> any(predicate: (T) -> bool) -> bool` |  | True when any member matches. |
| `.all()` | `<T> all(predicate: (T) -> bool) -> bool` |  | True when every member matches. |
| `.to_list()` | `<T> to_list() -> list<T>` |  | Members in insertion order. |
| `.to_set()` | `<T> to_set() -> set<T>` |  | The set itself. |
| `.iter()` | `<T> iter() -> iter<T>` |  | Lazy iterator over the members. |
| `.add()` | `<T> add(item: T) -> nil` | yes | Add `item`. |
| `.remove()` | `<T> remove(item: T) -> bool` | yes | Remove `item`; true when it was a member. |
| `.clear()` | `clear() -> nil` | yes | Remove every member. |

### Dict methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.len()` | `len() -> int` |  | Number of entries. |
| `.keys()` | `<K> keys() -> list<K>` |  | Keys in sorted order. |
| `.values()` | `<V> values() -> list<V>` |  | Values in key order. |
| `.entries()` | `<K, V> entries() -> list<{key: K, value: V}>` |  | `{key, value}` records in key order. |
| `.has()` | `has(key: string) -> bool` |  | True when `key` is present. |
| `.get()` | `get(key: string, default?: any) -> any` |  | Value at `key`, else `default` (nil when omitted). |
| `.merge()` | `<K, V> merge(other: dict<K, V>) -> dict<K, V>` |  | Copy with `other`'s entries added; `other` wins on conflicts. |
| `.map_values()` | `<K, V, U> map_values(f: (V) -> U) -> dict<K, U>` |  | Apply `f` to each value. |
| `.map_keys()` | `<K, V> map_keys(f: (K) -> string) -> dict<string, V>` |  | Rename each key to `f(key)`. |
| `.filter()` | `<K, V> filter(predicate: (V) -> bool) -> dict<K, V>` |  | Entries whose value satisfies `predicate`. |
| `.to_dict()` | `<K, V> to_dict() -> dict<K, V>` |  | The dict itself. |
| `.to_list()` | `<K, V> to_list() -> list<{key: K, value: V}>` |  | Same as `entries()`. |
| `.iter()` | `<K, V> iter() -> iter<Pair<K, V>>` |  | Lazy iterator over `Pair(key, value)`. |
| `.remove()` | `<V> remove(key: string) -> V?` | yes | Remove `key` and return its value, or nil when absent. |
| `.clear()` | `clear() -> nil` | yes | Remove every entry. |

### Range methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.len()` | `len() -> int` |  | Number of integers in the range. |
| `.empty()` | `empty() -> bool` |  | True when the range is empty. |
| `.contains()` | `contains(value: int) -> bool` |  | True when `value` is in the range. |
| `.first()` | `first() -> int?` |  | First integer, or nil when empty. |
| `.last()` | `last() -> int?` |  | Last integer, or nil when empty. |
| `.to_string()` | `to_string() -> string` |  | Source form such as `1..=5`. |
| `.iter()` | `iter() -> iter<int>` |  | Lazy iterator; other iterator methods lift the range automatically. |

### Iterator methods

| Method | Signature | Mutates | Description |
|---|---|---|---|
| `.iter()` | `<T> iter() -> iter<T>` |  | The iterator itself. |
| `.map()` | `<T, U> map(f: (T) -> U) -> iter<U>` |  | Lazily apply `f` to each item. |
| `.flat_map()` | `<T, U> flat_map(f: (T) -> list<U>) -> iter<U>` |  | Lazily apply `f` and flatten. |
| `.filter()` | `<T> filter(predicate: (T) -> bool) -> iter<T>` |  | Lazily keep items matching `predicate`. |
| `.take()` | `<T> take(count: int) -> iter<T>` |  | The first `count` items. |
| `.skip()` | `<T> skip(count: int) -> iter<T>` |  | Drop the first `count` items. |
| `.take_while()` | `<T> take_while(predicate: (T) -> bool) -> iter<T>` |  | Items until `predicate` first fails. |
| `.skip_while()` | `<T> skip_while(predicate: (T) -> bool) -> iter<T>` |  | Drop items while `predicate` holds. |
| `.zip()` | `<T, U> zip(other: iter<U>) -> iter<Pair<T, U>>` |  | Pair items with `other`, stopping at the shorter. |
| `.enumerate()` | `<T> enumerate() -> iter<Pair<int, T>>` |  | Pair each item with a 0-based index. |
| `.chain()` | `<T> chain(other: iter<T>) -> iter<T>` |  | Items of this iterator, then of `other`. |
| `.chunks()` | `<T> chunks(size: int) -> iter<list<T>>` |  | Non-overlapping chunks of `size`. |
| `.windows()` | `<T> windows(size: int) -> iter<list<T>>` |  | Sliding windows of `size`. |
| `.to_list()` | `<T> to_list() -> list<T>` |  | Drain into a list. |
| `.to_set()` | `<T> to_set() -> set<T>` |  | Drain into a set. |
| `.to_dict()` | `to_dict() -> dict<string, any>` |  | Drain `Pair(key, value)` items into a dict. |
| `.count()` | `count() -> int` |  | Drain and count the items. |
| `.sum()` | `sum() -> number` |  | Drain and sum numeric items. |
| `.min()` | `<T> min() -> T?` |  | Drain and return the smallest item. |
| `.max()` | `<T> max() -> T?` |  | Drain and return the largest item. |
| `.first()` | `<T> first() -> T?` |  | The next item, or nil when exhausted. |
| `.last()` | `<T> last() -> T?` |  | Drain and return the final item. |
| `.find()` | `<T> find(predicate: (T) -> bool) -> T?` |  | First item matching `predicate`. |
| `.any()` | `<T> any(predicate: (T) -> bool) -> bool` |  | True when any item matches. |
| `.all()` | `<T> all(predicate: (T) -> bool) -> bool` |  | True when every item matches. |
| `.for_each()` | `<T> for_each(f: (T) -> any) -> nil` |  | Drain, calling `f` on each item. |
| `.reduce()` | `<T, U> reduce(initial: U, f: (U, T) -> U) -> U` |  | Drain into an accumulator. |

### Removed method spellings

Each of these is a type error (`HARN-NAM-013`).
`harn fix --apply --safety behavior-preserving` rewrites the ones with a
mechanical replacement.

| Receiver | Removed | Use instead |
|---|---|---|
| `string` | `.count()` | did you mean `len`? |
| `string` | `.includes()` | did you mean `contains`? |
| `string` | `.lowercase()` | did you mean `lower`? |
| `string` | `.to_lower()` | did you mean `lower`? |
| `string` | `.uppercase()` | did you mean `upper`? |
| `string` | `.to_upper()` | did you mean `upper`? |
| `string` | `.reverse()` | did you mean `reversed`? |
| `string` | `.rfind()` | did you mean `last_index_of`? |
| `list` | `.count()` | did you mean `len`? |
| `list` | `.includes()` | did you mean `contains`? |
| `list` | `.every()` | did you mean `all`? |
| `list` | `.chunk()` | did you mean `chunks`? |
| `list` | `.each_slice()` | did you mean `chunks`? |
| `list` | `.window()` | did you mean `windows`? |
| `list` | `.each_cons()` | did you mean `windows`? |
| `list` | `.sliding_window()` | did you mean `windows`? |
| `list` | `.appending()` | use `xs.push(v)` to append in place, or `xs + [v]` for a new list |
| `list` | `.dropping_last()` | use `xs.pop()` to remove the last element in place, or `xs.slice(0, -1)` for a new list |
| `set` | `.count()` | did you mean `len`? |
| `set` | `.includes()` | did you mean `contains`? |
| `set` | `.every()` | did you mean `all`? |
| `set` | `.intersect()` | did you mean `intersection`? |
| `set` | `.adding()` | use `s.add(v)` on a `let` binding, or `s.union(set([v]))` for a new set |
| `set` | `.removing()` | use `s.remove(v)` on a `let` binding, or `s.difference(set([v]))` for a new set |
| `set` | `.delete()` | use `s.remove(v)` on a `let` binding, or `s.difference(set([v]))` for a new set |
| `dict` | `.count()` | did you mean `len`? |
| `dict` | `.merging()` | did you mean `merge`? |
| `dict` | `.rekeyed()` | did you mean `map_keys`? |
| `dict` | `.rekey()` | did you mean `map_keys`? |
| `dict` | `.removing()` | use `d.remove(key)` on a `let` binding, or `omit(d, [key])` from `std/json` for a new dict |
| `range` | `.count()` | did you mean `len`? |
| `range` | `.includes()` | did you mean `contains`? |
<!-- END GENERATED: builtin methods -->

## Path functions

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `dirname(path)` | path: string | string | Directory component of path |
| `basename(path)` | path: string | string | File name component of path |
| `extname(path)` | path: string | string | File extension including dot (e.g., `.harn`) |
| `path_join(parts...)` | parts: strings | string | Join path components |
| `glob_match(pattern, candidate)` | pattern: string, candidate: string | bool | Match a workspace-relative path with the slash-aware semantics capability policy applies to path-keyed tool argument patterns: `*` and `?` stay within one segment, `**` crosses directories, `{a,b}` alternates, and a candidate equal to the pattern always matches |
| `harness.fs.workspace_info(path, workspace_root?)` | path: string, workspace_root?: string | dict | Classify a path as `workspace_relative`, `host_absolute`, or `invalid`, and project both workspace-relative and host-absolute forms when known |
| `path_workspace_normalize(path, workspace_root?)` | path: string, workspace_root?: string | string or nil | Normalize a path into workspace-relative form when it is safely inside the workspace (including common leading-slash drift like `/packages/...`) |
| `harness.fs.workspace_canonicalize_existing(path, workspace_root?)` | path: string, workspace_root?: string | string or nil | Canonicalize an existing root and path through the filesystem, returning the canonical workspace-relative child only when it remains under that canonical root. Missing paths and symlink escapes return nil; this never applies root-drift recovery |

## File I/O

Filesystem authority lives on `HarnessFs`; the former ambient filesystem
builtins were deleted.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.fs.read_text(path)` | path: string | string | Read an entire file as UTF-8, or return raw source for embedded `std/...harn.prompt` assets. Filesystem failures throw structured `{error: "io_error", kind, message}`; policy denials remain categorized runtime errors |
| `harness.fs.read_text_result(path)` | path: string | `Result<string, {error, kind, message}>` | Non-throwing read with the same cache and embedded-asset behavior |
| `harness.fs.read_lines_page_result(path, options?)` | path: string, options?: dict | `Result<{lines, next_offset, next_line, done}, {error, kind, message}>` | Read a byte- and line-bounded page of complete UTF-8 lines. Options are `offset`, `line`, `max_lines`, and `max_bytes`; oversized lines are rejected rather than split |
| `harness.fs.read_lines_append_page_result(path, options?)` | path: string, options?: dict | `Result<{lines, next_cursor, reset_reason?, partial_tail_bytes, caught_up}, {error, kind, message}>` | Incrementally read newline-committed UTF-8 lines. The cursor includes byte/line position, file identity, observed size, and optional caller generation; replacement, truncation, and generation changes reset explicitly |
| `harness.fs.package_snapshot_open(project_root)` | project_root: string | `{handle, generation, packages_root, lock_path, lock_digest, packages}` or nil | Acquire the current immutable package generation and exact locked package names while holding its reader lease. Pair every non-nil receipt with `harness.fs.package_snapshot_close(receipt.handle)`, normally in `defer` |
| `harness.fs.package_snapshot_close(handle)` | handle: string | bool | Release a package-generation reader lease; returns false when the handle was not open |
| `harness.fs.write_text(path, content)` | path: string, content: string | nil | Write string to file. Throws on failure |
| `harness.fs.replace_text(path, content, options?)` | path: string, content: string, options?: dict | receipt | Atomically replace complete text. An optional `expected_sha256` lease returns a non-mutating `stale` receipt when outdated. Options also control create, overwrite, parent creation, and `namespace`/`flush` durability |
| `harness.fs.replace_text_result(path, content, options?)` | path: string, content: string, options?: dict | `Result<receipt, failure>` | Non-throwing text replacement |
| `harness.fs.replace_bytes(path, content, options?)` | path: string, content: bytes, options?: dict | receipt | Byte form of conditional replacement |
| `harness.fs.replace_bytes_result(path, content, options?)` | path: string, content: bytes, options?: dict | `Result<receipt, failure>` | Non-throwing byte replacement |
| `harness.fs.append(path, content)` | path: string, content: string | nil | Append string to file, creating it if it doesn't exist. Throws on failure |
| `harness.fs.append_locked(path, content, options?)` | path: string, content: string, options?: dict | nil | Append string to file while holding a cross-process advisory lock. Options: `timeout_ms` (default 10000), `sync_data` (default false) |
| `harness.fs.copy(src, dst)` | src: string, dst: string | nil | Copy a file. Throws on failure |
| `harness.fs.delete(path)` | path: string | nil | Delete a file or directory (recursive). Throws on failure |
| `harness.fs.exists(path)` | path: string | bool | Check if a file or directory exists |
| `harness.fs.status(path, access?)` | path: string, access: `"read"`/`"write"`/`"delete"` (default `"read"`) | dict | Structured path visibility probe. Returns statuses such as `present_file`, `present_dir`, `present_other`, `missing`, `scope_denied`, `read_only_denied`, or `stat_error` without collapsing sandbox scope denial into absence |
| `harness.fs.list_dir(path?)` | path: string (default `"."`) | list | List directory contents as sorted list of file names. Throws on failure |
| `harness.fs.walk(path, options?)` | path: string, options: dict | list or handle dict | Recursively list files/directories, honoring the project ignore stack. Options: `ignore_policy` (`none`, `builtin`, `project`; default `project`), `max_depth`, `follow_symlinks`, `background`. Dotfiles are always listed; hidden-file filtering is a separate axis from the ignore stack |
| `harness.fs.glob(pattern, base_or_options?, options?)` | pattern: string, base: string or options: dict | list or handle dict | Match files under a base directory, honoring the project ignore stack. `*` matches within one path segment; `**` crosses directories. Options: `ignore_policy` (`none`, `builtin`, `project`; default `project`), `background`. Dotfiles are always matched |
| `harness.fs.find_text(root, pattern, options?)` | root: string, pattern: string, options: dict | list, bool, int, or handle dict | Search files under a root and return `{path, line, col, column, text}` hits. Options: `mode` (`hits`, `exists`, `count`), `preset` (`default`, `source`), `ignore_policy` (`none`, `builtin`, `project`; default `project`), `include`, `exclude`, `max_depth`, `max_filesize`/`max_file_size`, `threads`, `parallel`, `follow_symlinks`, `include_hidden`, `case_sensitive`/`case_insensitive`, `fixed_strings`, `max_matches`, `background` |
| `harness.fs.find_evidence(roots, patterns, options?)` | roots: list, patterns: list, options: dict | receipt or handle dict | Walk labeled roots once for labeled literal patterns. Returns deterministic path-relative hits and settled per-root status. Options: `preset`, `ignore_policy` (`none`, `builtin`, `project`; default `project`), `include`, `exclude`, `max_depth`, `max_filesize`/`max_file_size`, `threads`, `follow_symlinks`, `include_hidden`, ASCII `case_insensitive`, `max_matches`, `max_matches_per_root`, `background` |
| `harness.fs.mkdir(path)` | path: string | nil | Create directory and all parent directories. Throws on failure |
| `harness.fs.stat(path, options?)` | path: string, options?: `{follow_symlinks?: bool}` | `{size, is_file, is_dir, is_symlink, readonly, modified?, mode?, identity?}` | File metadata. Follows symbolic links by default; set `follow_symlinks: false` to inspect the link itself. Unix hosts report permission bits in `mode` and an opaque file `identity`; other hosts omit both. Throws on failure |
| `harness.fs.temp_dir()` | none | string | System temporary directory path |
| `harness.fs.workspace_temp_dir()` | none | string | Return a workspace-local scratch directory, creating it lazily |
| `harness.fs.mkdtemp_in_workspace(prefix?)` | prefix: string (default `"harn-"`) | string | Create a uniquely named directory under `harness.fs.workspace_temp_dir()` |
| `harness.fs.mkdtemp(prefix?)` | prefix: string (default `"harn-"`) | string | Create a uniquely named host-temp directory. The caller owns cleanup; prefer the workspace form for sandbox-visible scratch files |
| `harness.fs.render_prompt(path, bindings?)` | path: string, bindings: dict | string | Read and render a prompt asset. Supports source-relative, `@/<rel>`, `@<alias>/<rel>`, and embedded `std/...harn.prompt` paths |
| `harness.fs.render_template(template, bindings?)` | template: string, bindings: dict | string | Render an inline template through the same engine |
| `harness.fs.render_prompt_with_provenance(path, bindings?)` | path: string, bindings: dict | dict | Render a prompt asset and return provenance alongside the text |

## Environment and system

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.env.get(name)` | name: string | string or nil | Read environment variable |
| `harness.env.get_or(name, default)` | name: string, default: any | string or default | Read environment variable, or return `default` when unset. One-line replacement for the common `let v = harness.env.get(K); if v { v } else { default }` pattern |
| `harness.clock.timestamp()` | none | float | Unix timestamp in seconds with sub-second precision |
| `harness.clock.elapsed()` | none | int | Milliseconds since VM startup |
| `harness.process.find_executable(program)` | program: non-empty bare name | string or nil | Read the executable selection used by the process launcher without running it. Returns nil when unresolved. |
| `harness.process.exec(cmd, args...)` | cmd: string, args: strings | dict | Execute argv and return stdout/stderr plus status metadata and `success` |
| `harness.process.exec_at(dir, cmd, args...)` | dir: string, cmd: string, args: strings | dict | Execute argv inside a specific directory |
| `harness.process.shell(cmd)` | cmd: string | dict | Execute a user-authored shell command |
| `harness.process.shell_at(dir, cmd)` | dir: string, cmd: string | dict | Execute a shell command inside a specific directory |
| `harness.process.run(command)` | `{program, args?, cwd?, env?, stdin?, timeout_ms?}` | closed record | Run a child process and wait for it to finish. The result has typed `exit_code`, `stdout`, `stderr`, `duration_ms`, `success`, and `timed_out` fields. On timeout, Harn kills the child and returns `exit_code: -1`, `success: false`, and `timed_out: true`. |
| `harness.term.width()` | none | int | Current terminal column count |
| `harness.term.height()` | none | int | Current terminal row count |
| `harness.runtime.exit(code)` | code: int (default 0) | never | Terminate the process |
| `harness.system.identity()` | none | dict | Host identity projection with `username`, `hostname`, and `pid` fields. `username` reads `$USER`, `$LOGNAME`, then `$USERNAME`, and falls back to the passwd entry for the real uid, so it is set even under a container, a systemd unit, or a cron job where none of those variables exist. |
| `harness.system.platform()` | none | dict | Platform projection with `os` (`"darwin"`, `"linux"`, or `"windows"`) and `arch` fields |
| `harness.random.uuid()` | none | string | Generate a random v4 UUID |
| `uuid_parse(str)` | str: string | string or nil | Parse and canonicalize a UUID string, or return nil if invalid |
| `uuid_v5(namespace, name)` | namespace: UUID or `"dns"\|"url"\|"oid"\|"x500"`, name: string | string | Generate a deterministic namespaced v5 UUID |
| `harness.random.uuid_v7()` | none | string | Generate a time-ordered v7 UUID |
| `uuid_nil()` | none | string | Return the all-zero nil UUID |
| `harness.fs.home_dir()` | none | string | User home directory |
| `harness.fs.cwd()` | none | string | Current working directory |
| `harness.fs.source_dir()` | none | string | Directory of the currently-executing `.harn` file (falls back to cwd) |
| `harness.fs.project_root()` | none | string or nil | Nearest ancestor directory containing `harn.toml` |
| `harness.fs.runtime_paths()` | none | `{execution_root: string, asset_root: string, state_root: string, run_root: string, worktree_root: string}` | Resolved runtime path model. `state_root` / `run_root` / `worktree_root` honor `HARN_STATE_DIR` / `HARN_RUN_DIR` / `HARN_WORKTREE_DIR`, so ask here instead of writing `.harn` by hand |
| `harness.clock.date_iso()` | none | string | Current UTC time in ISO 8601 format |

`find_executable` searches the parent process's current `PATH` and, on Windows,
`PATHEXT`, through the same selector the sandboxed process launcher uses. It
accepts names such as `python3`, not paths. It reads file metadata without
running a version probe or changing runtime state, so tool preparation can use
it. A selected file does not prove that it can start, has a particular version,
or passes a verifier; those facts require execution. Nil means unresolved,
including an unavailable search path or unreadable candidate.

When the OS cannot start an argv-style process, `harness.process.exec`
throw `{error: "io_error", kind, message, category: "environment"}`. `kind`
uses stable values such as `not_found` and `permission_denied`; branch on it
instead of matching platform-specific prose. A process that starts and exits
nonzero still returns its ordinary result record.

For interactive terminal presentation, import `std/tui`. It provides
`page({title?, body, format?, no_pager?, footer?})`, `terminal_width()`,
`rule()`, and `clear()` on top of the TTY-aware stdout primitives.

## Regular expressions

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `regex_match(pattern, text, flags?)` | pattern: string, text: string, flags: string | list or nil | Find all non-overlapping matches. Optional flags: `i`, `m`, `s`, `x` |
| `regex_split(text, pattern, flags?)` | text: string, pattern: string, flags: string | list | Split text by regex matches |
| `regex_replace(pattern, replacement, text, flags?)` | pattern: string, replacement: string, text: string, flags: string | string | Replace all matches. Optional flags: `i`, `m`, `s`, `x`. Throws on invalid regex |
| `regex_captures(pattern, text, flags?)` | pattern: string, text: string, flags: string | list | Find all matches with capture group details and positions. Optional flags: `i`, `m`, `s`, `x` |

### regex_captures

Returns a list of dicts, one per match. Each dict contains:

- `match` -- the full matched string
- `groups` -- a list of positional capture group values (from `(...)`)
- `start` / `end` -- character (code-point) offsets of the match in `text`,
  consistent with `substring`/`index_of`/`len`
- `line` -- 1-based line of the match start (the equivalent of
  `text.count("\n", 0, start) + 1`), for positional diagnostics
- Named capture groups (from `(?P<name>...)`) appear as additional keys.
  The names `match`, `groups`, `start`, `end`, and `line` are reserved: a
  pattern that names a group with one of them throws instead of overwriting
  the built-in value

```harn
const results = regex_captures("(\\w+)@(\\w+)", "alice@example bob@test")
// [
//   {match: "alice@example", groups: ["alice", "example"],
//    start: 0, end: 13, line: 1},
//   {match: "bob@test", groups: ["bob", "test"],
//    start: 14, end: 22, line: 1}
// ]
```

Named capture groups are added as top-level keys on each result dict:

```harn
const named = regex_captures(
  "(?P<user>\\w+):(?P<role>\\w+)", "alice:admin",
)
// [{match: "alice:admin", groups: ["alice", "admin"],
//   user: "alice", role: "admin"}]
```

Returns an empty list if there are no matches. Throws on invalid regex.

## Encoding

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `base64_encode(string)` | string: string | string | Base64 encode a string (standard alphabet with padding) |
| `base64_decode(string)` | string: string | string | Base64 decode a string. Throws on invalid input |
| `base64url_encode(string)` | string: string | string | Base64 encode a string with the URL-safe alphabet and no padding |
| `base64url_decode(string)` | string: string | string | Decode a URL-safe base64 string without padding into a UTF-8 string (lossy for non-UTF-8 payloads). Throws on invalid input |
| `bytes_from_base64url(string)` | string: string | bytes | Decode URL-safe base64 (padded or unpadded) into raw `bytes`. Rejects the standard `+`/`/` alphabet. Use this for binary payloads that must round-trip with `bytes_to_base64url` / `base64url_encode` |
| `bytes_to_base64url(bytes_or_string)` | bytes_or_string: bytes or string | string | Encode bytes (or UTF-8 string bytes) as URL-safe base64 without padding |
| `base32_encode(string)` | string: string | string | Base32 encode a string using the RFC 4648 alphabet with padding |
| `base32_decode(string)` | string: string | string | Decode a base32 string. Throws on invalid input |
| `hex_encode(string)` | string: string | string | Hex encode a string as lowercase ASCII |
| `hex_decode(string)` | string: string | string | Decode a hex string. Throws on invalid input |
| `url_encode(string)` | string: string | string | URL percent-encode a string. Unreserved characters (alphanumeric, `-`, `_`, `.`, `~`) pass through unchanged |
| `url_decode(string)` | string: string | string | Decode a URL-encoded string. Decodes `%XX` sequences and `+` as space |

Example:

```harn
const encoded = base64_encode("Hello, World!")
harness.stdio.log(encoded)                  // SGVsbG8sIFdvcmxkIQ==
harness.stdio.log(base64_decode(encoded))   // Hello, World!
```

```harn
harness.stdio.log(base64url_encode(">>>???///"))     // Pj4-Pz8_Ly8v
const raw = bytes_from_hex("0001ff80")
harness.stdio.log(bytes_to_base64url(raw))           // AAH_gA
// 0001ff80 (padded ok)
harness.stdio.log(bytes_to_hex(bytes_from_base64url("AAH_gA==")))
harness.stdio.log(base32_encode("foobar"))           // MZXW6YTBOI======
harness.stdio.log(hex_encode("hello"))               // 68656c6c6f
harness.stdio.log(hex_decode("68656c6c6f"))          // hello
```

```harn
harness.stdio.log(url_encode("hello world"))         // hello%20world
harness.stdio.log(url_decode("hello%20world"))       // hello world
harness.stdio.log(url_encode("a=1&b=2"))             // a%3D1%26b%3D2
harness.stdio.log(url_decode("hello+world"))         // hello world
```

## Hashing

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `sha256(string)` | string: string | string | SHA-256 hash, returned as a lowercase hex-encoded string |
| `harness.crypto.sha256(string_or_bytes)` | string_or_bytes: string or bytes | string | Harness-scoped SHA-256 hash, returned as lowercase hex. Accepts `bytes` directly without stringifying, so content-addressing scripts can hash binary payloads unambiguously |
| `sha256_hex(string_or_bytes)` | string_or_bytes: string or bytes | string | Compatibility alias for `harness.crypto.sha256(...)`. For string inputs the digest matches `sha256(...)` |
| `md5(string)` | string: string | string | MD5 hash, returned as a lowercase hex-encoded string |
| `hash_value(value)` | value: any | int | Equality-compatible value hash |

`hash_value` returns the same integer for values that compare equal with `==`.
Unequal values can share a hash; confirm equality after a hash lookup. Results
have no stability guarantee across processes or Harn versions. For stored
content identities, hash a documented serialized representation with `sha256`.

Example:

```harn
fn main(harness: Harness) {
  // 2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824
  harness.stdio.log(sha256("hello"))
  harness.stdio.log(harness.crypto.sha256(bytes_from_string("hello")))
  harness.stdio.log(md5("hello"))     // 5d41402abc4b2a76b9719d911017c592
}
```

### HMAC and signature comparison

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `hmac_sha256(key, message)` | key: string, message: string | string | HMAC-SHA256 as a lowercase hex-encoded string. Most webhook providers (GitHub, Stripe) send signatures in this form |
| `hmac_sha256_base64(key, message)` | key: string, message: string | string | HMAC-SHA256 as standard base64 (used by Slack-style signatures) |
| `aws_sigv4_headers(spec)` | spec: dict | dict | Deterministically sign one AWS HTTP request with explicit credentials using AWS's maintained SigV4 implementation; does not perform network I/O |
| `constant_time_eq(a, b)` | a: string, b: string | bool | Timing-safe string equality. Always use this to compare HMAC signatures — plain `==` can leak the signature byte-by-byte through timing differences |
| `signed_url(base, claims, secret, expires_at, options?)` | base: string, claims: dict, secret: string, expires_at: int, options: dict | string | Create a short-lived HMAC-SHA256 signed absolute URL or absolute path. The signature is URL-safe base64 without padding |
| `verify_signed_url(url, secret_or_keys, now, options?)` | url: string, secret_or_keys: string or dict, now: int, options: dict | dict | Verify a signed URL/path with constant-time signature comparison and optional clock skew. Returns `{valid, reason, signature_valid, expired, expires_at, kid, claims}` |
| `jwt_sign(alg, claims, private_key)` | alg: string, claims: dict, private_key: string | string | Sign a compact JWT/JWS using a PEM private key. Supports `ES256` with P-256 EC private keys and `RS256` with RSA private keys |

Example (GitHub-style webhook signature verification):

```harn
const signature = "sha256=" + hmac_sha256(secret, raw_body)
if !constant_time_eq(signature, request_signature) {
  throw "invalid signature"
}
```

Example (one AWS REST/JSON request against `http_mock`):

```harn
const body = "{\"TableName\":\"Items\"}"
const url = "https://dynamodb.us-east-1.amazonaws.com/"
http_mock("POST", url, {status: 200, body: "{\"ok\":true}", headers: {}})

const signed = aws_sigv4_headers({
  method: "POST",
  url: url,
  service: "dynamodb",
  region: "us-east-1",
  body: body,
  access_key_id: access_key_id,
  secret_access_key: secret_access_key,
  session_token: session_token,
  headers: {
    "Content-Type": "application/x-amz-json-1.0",
    "X-Amz-Target": "DynamoDB_20120810.DescribeTable",
  },
  timestamp: date_format(harness.clock.now().timestamp, "%Y%m%dT%H%M%SZ"),
})

const response = harness.net.request("POST", url, {
  body: body,
  headers: signed.headers,
})
```

`aws_sigv4_headers(...)` uses AWS's maintained SigV4 implementation but is
intentionally not a service client. It exists so focused connector packages can
sign a single AWS call when a product workflow needs one. Credentials must come
from the caller or secret provider. `timestamp` is required to keep signing
deterministic; pass a fixed value in tests or format the current time at the call
site. Temporary credentials are supported via `session_token`, which emits and
signs `X-Amz-Security-Token`. Errors name only invalid fields or signing rules
and do not include access keys, secret access keys, session tokens, derived
signing keys, or signed headers. Normal transcript and `http_mock_calls()`
redaction treat
`Authorization` and `X-Amz-Security-Token` as sensitive headers.

Example (short-lived receipt or artifact link):

```harn
const expires_at = harness.clock.timestamp() + 300
const link = signed_url(
  "https://portal.example.test/receipts/r_123",
  {artifact: "transcript.json"},
  receipt_secret,
  expires_at,
  {kid: "v2"},
)

const verified = verify_signed_url(
  link,
  {v1: old_receipt_secret, v2: receipt_secret},
  harness.clock.timestamp(),
  {skew_seconds: 30},
)
if !verified.valid {
  throw "invalid receipt link: " + verified.reason
}
```

`signed_url` accepts either an absolute URL with a host or an absolute path
beginning with `/`. Existing query parameters and `claims` are merged, reserved
parameters are then added, and the query is canonicalized by percent-encoding
each key/value with RFC 3986 unreserved characters left plain and sorting
encoded pairs lexicographically. Paths preserve `/`, preserve existing `%XX`
escapes with uppercase hex, and percent-encode other non-unreserved bytes. The
signed payload is the version marker, canonical resource (origin + path for
URLs, path for paths), and canonical query without the signature. Default
parameter names are `exp`, `kid`, and `sig`; override them with `expires_param`,
`kid_param`, and `signature_param` in `options`. `kid` is optional when signing;
verification can use either one secret string or a dict mapping key ids to
secrets.

JWT signing expects `claims` to be a JSON object. The private key must be PEM encoded:
`ES256` accepts PKCS#8 EC private keys such as `-----BEGIN PRIVATE KEY-----`;
`RS256` accepts RSA private keys such as `-----BEGIN RSA PRIVATE KEY-----` or
PKCS#8 private keys. Invalid algorithms, non-dict claims, and malformed PEM
keys throw runtime errors.

```harn
const token = jwt_sign(
  "ES256",
  {
    iss: app_id,
    iat: harness.clock.timestamp(),
    exp: harness.clock.timestamp() + 600,
  },
  harness.fs.read_text("github-app-private-key.pem"),
)
```

### Cookies and sessions

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `cookie_parse(headers)` | headers: string, list, or dict | dict | Parse request `Cookie` header values into `{cookies, pairs, duplicates, invalid}`. `cookies` keeps the first value for each name; `duplicates` records all values for repeated names |
| `cookie_serialize(name, value, options?)` | name: string, value: string, options: dict | string | Serialize one `Set-Cookie` value. Options support `http_only`, `secure`, `same_site`, `path`, `domain`, `max_age`, and `expires` |
| `harness.net.cookie_delete(name, options?)` | name: string, options: dict | string | Serialize a deletion cookie with `Max-Age=0` and a Unix epoch `Expires`; secure session defaults are applied unless overridden |
| `cookie_sign(value, secret)` | value: string, secret: string | string | Return a tamper-evident value using the `cookie` crate's signed-jar format; `secret` must contain at least 32 bytes of cryptographically random data |
| `cookie_verify(signed_value, secret)` | signed_value: string, secret: string | dict | Verify a signed cookie value and return `{ok, value, error}` without throwing on signature failure |
| `session_sign(payload, secret)` | payload: any JSON value, secret: string | string | Return a stateless signed session token containing the JSON payload |
| `session_verify(token, secret)` | token: string, secret: string | dict | Verify a stateless session token and return `{ok, payload, error}` without throwing on signature failure |
| `session_cookie(name, payload, secret, options?)` | name: string, payload: any JSON value, secret: string, options: dict | string | Serialize a signed session cookie. Defaults are `Path=/`, `HttpOnly`, `Secure`, and `SameSite=Lax` |
| `session_from_cookies(headers, name, secret)` | headers: string/list/dict, name: string, secret: string | dict | Parse request cookies, read `name`, and verify it as a stateless session token |
| `cookie_round_trip(request_cookie?, set_cookie)` | request_cookie: string/list/dict, set_cookie: string/list/dict | dict | Test helper that applies response `Set-Cookie` headers to an existing request cookie header and returns `{cookie_header, cookies}` for the next request |

`cookie_parse` accepts a raw `Cookie` string, a list of strings, or a headers
dict containing `Cookie`/`cookie`. Empty segments are ignored. Invalid segments
are skipped and reported in `invalid`. When the same cookie name appears more
than once, `cookies[name]` keeps the first value and `duplicates[name]` contains
all observed values in wire order.

```harn
const parsed = cookie_parse("sid=abc; theme=light; sid=old")
harness.stdio.log(parsed.cookies.sid)       // abc
harness.stdio.log(parsed.duplicates.sid[1]) // old
```

`cookie_serialize` delegates RFC parsing and serialization to the maintained
`cookie` crate. `SameSite=None` automatically adds `Secure`.

```harn
const header = cookie_serialize("theme", "dark", {
  path: "/",
  max_age: 3600,
  http_only: true,
  secure: true,
  same_site: "Strict",
})
```

`cookie_sign` and the `session_*` helpers require at least 32 bytes of
cryptographically random key material. They are stateless: all trusted session
data lives inside the signed cookie token. For store-backed sessions, put only
an opaque session ID in the cookie and store mutable server-side state with
`store_*`, `shared_map_*`, or an application database.

```harn
const set_cookie = session_cookie("harn_session", {user: "alice"}, secret)
const next_request = cookie_round_trip(set_cookie)
const session = session_from_cookies(
  next_request.cookie_header, "harn_session", secret,
)
if !session.ok {
  throw "invalid session"
}
```

## Date/Time

For civil-time workflows, import `std/calendar`. It provides ISO week and
quarter helpers, start/end-of-period boundaries, DST-explicit local datetime
construction, supported country/timezone metadata, and business-calendar
helpers such as `add_business_days` and `next_business_day`.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.clock.now()` | none | dict | Current UTC datetime as dict with `year`, `month`, `day`, `hour`, `minute`, `second`, `weekday`, `timestamp`, and `iso8601` fields |
| `harness.clock.date_iso()` | none | string | Current UTC datetime as RFC 3339 / ISO 8601 string |
| `date_parse(str)` | str: string | int or float | Parse RFC 3339 timestamps, minute-precision timestamps with offsets, or `YYYY-MM-DD` with an optional `HH:MM[:SS[.fraction]]` time separated by `T` or a space. Times without offsets use UTC. Invalid dates, offsets, and trailing text throw |
| `date_format(dt, format?, tz?)` | dt: float, int, or dict; format: string (default `"%Y-%m-%d %H:%M:%S"`); tz: IANA timezone string | string | Format a timestamp or date dict using chrono/strftime format codes such as `%Y`, `%m`, `%d`, `%H`, `%M`, `%S`, `%A`, `%B`, `%Z`, `%z`, `%:z`, `%f`, `%3f`, and `%s`. Negative pre-epoch timestamps are supported. Invalid format codes throw |
| `date_in_zone(dt, tz)` | dt: float, int, or dict; tz: IANA timezone string | dict | Convert a timestamp into timezone-local fields: `year`, `month`, `day`, `hour`, `minute`, `second`, `weekday`, `zone`, `offset_seconds`, `timestamp`, and `iso8601` |
| `date_to_zone(dt, tz)` | dt: float, int, or dict; tz: IANA timezone string | string | Convert a timestamp to an RFC 3339 string with the timezone's offset |
| `date_from_components(parts, tz?)` | parts: dict; tz: IANA timezone string (default UTC) | int or float | Build a Unix timestamp from `{year, month, day, hour?, minute?, second?}` interpreted in the given timezone |
| `date_add(dt, duration)` | dt: float, int, or dict; duration: duration | int or float | Add a duration to a timestamp, keeping fractional seconds within floating-point precision. Throws if the result is outside the supported date range |
| `date_diff(a, b)` | a, b: float, int, or dict | duration | Return the signed duration `a - b` |
| `duration_ms(n)` | n: number | duration | Create a duration from milliseconds |
| `duration_seconds(n)` | n: number | duration | Create a duration from seconds |
| `duration_minutes(n)` | n: number | duration | Create a duration from minutes |
| `duration_hours(n)` | n: number | duration | Create a duration from hours |
| `duration_days(n)` | n: number | duration | Create a duration from days |
| `duration_to_seconds(duration)` | duration: duration | int | Convert a duration to whole seconds |
| `duration_to_human(duration)` | duration: duration | string | Format a compact duration such as `"3h 14m"` |
| `weekday_name(dt, tz?)` | dt: float, int, or dict; tz: IANA timezone string | string | Weekday name for a timestamp, optionally in a timezone |
| `month_name(dt, tz?)` | dt: float, int, or dict; tz: IANA timezone string | string | Month name for a timestamp, optionally in a timezone |

Migration note: `date_parse` no longer extracts digits from malformed input.
Use one of the formats above; strings such as `"2026/04/25"` throw.

## Vision

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `vision_ocr(image, options?)` | image: string or dict, options: dict | dict | Run deterministic OCR over an image and return `StructuredText` with `text`, `blocks`, `lines`, `tokens`, `source`, `backend`, and `stats`. `image` may be a path string, `{path, ...}`, `{storage: {path}, ...}`, `{bytes_base64, mime_type, name?}`, or `{data_url, name?}`. `options.language` sets the Tesseract language code when the default backend is in use |

Path-backed inputs obey the active handler `workspace_roots` read boundary.
Audit events record image metadata and hashes, not raw image bytes.

Example:

```harn
import "std/vision"

const text = ocr("fixtures/receipt.png", {language: "eng"})
harness.stdio.log(text.text)
harness.stdio.log(text.tokens[0]?.text)
harness.stdio.log(text.source.sha256)
```

## Testing

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `assert(condition, msg?)` | condition: any, msg: string (optional) | nil | Assert value is truthy. Throws with message on failure |
| `assert_eq(a, b, msg?)` | a: any, b: any, msg: string (optional) | nil | Assert two values are equal. Throws with message on failure |
| `assert_ne(a, b, msg?)` | a: any, b: any, msg: string (optional) | nil | Assert two values are not equal. Throws with message on failure |

## Test results

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `parse_junit_xml(input)` | input: string or bytes | list of case records | Parse a complete JUnit report. Invalid input returns `[]`; a partial report never returns a passing prefix |
| `parse_junit_xml_result(input)` | input: string or bytes | Result of case records or a report error | Distinguish a valid empty suite from malformed XML, inconsistent totals, or unsupported case outcomes |

JUnit XML is the de facto interchange format for compiled-language test
runners — GTest with `--gtest_output=xml`, Maven Surefire and Gradle for
JUnit, xUnit/.NET — and is also emitted by pytest, vitest, and
cargo-nextest's JUnit dialect. Each returned dict has the shape:

| Key | Type | Description |
|---|---|---|
| `name` | string | Fully qualified test name (`classname::name` when a `classname` attribute is present, else `name` alone) |
| `status` | string | One of `"passed"`, `"failed"`, `"skipped"`, `"errored"` |
| `duration_ms` | int | `time` attribute in seconds, converted to milliseconds |
| `message` | string or nil | Concatenation of any `<failure>` / `<error>` `message` attribute and child text |
| `stdout` | string or nil | Captured `<system-out>` content |
| `stderr` | string or nil | Captured `<system-err>` content |
| `path` | string or nil | Producer's `file` attribute |
| `line` | int or nil | Producer's `line` attribute |

Use `parse_junit_xml_result` for verification gates. Its error has `kind`
(`invalid_xml`, `invalid_report`, or `resource_limit`) and `message`. A valid
empty suite returns `Ok([])`; a test gate must still require a nonempty set of
executed cases. A successful process exit alone does not establish that tests
ran. Declared `tests`, `failures`, `errors`, and `skipped` totals must match the
observed cases. DTDs are refused. The parser accepts at most 32 MiB, one million
XML nodes, and 128 levels of nesting.

```harn
pipeline summarize(harness: Harness) {
  const xml = harness.fs.read_text("build/test-results/test-results.xml")
  const cases = parse_junit_xml(xml)
  const failed = cases.filter({ case ->
    case.status == "failed" || case.status == "errored"
  })
  harness.stdio.log("failures: ${len(failed)} of ${len(cases)}")
  for case in failed {
    harness.stdio.log("  ${case.name}: ${case.message}")
  }
}
```

## HTTP

Request bodies accept UTF-8 strings or raw `bytes`. Set `response_type: "bytes"`
to receive a buffered body in `body_bytes`; `body` is then an empty string.
The default `response_type: "text"` returns UTF-8 text in `body` and omits
`body_bytes`. Other response types fail before a request. `max_response_bytes`
limits both modes, including responses without a declared content length.

Multipart parts accept `headers` alongside `name`, `value`/`value_base64`/`path`,
`filename`, and `content_type`. `Content-Type` and `Content-Disposition` use
those dedicated fields; duplicate or invalid part headers fail before sending.
Named-input output filtering applies to both text and byte responses.
HTTP mock call records retain the text preview in `body` and the exact request
bytes in `body_bytes` when a body was provided. Private-input filtering applies
before either view is recorded. The Rust `HttpMockCallSnapshot` exposes the text
preview in `body`; `body_bytes` is available in Harn mock call records.

`connector_http_request` carries byte bodies through successful and failed
responses. `redact_error_body: true` also removes bytes from failures.
`connector_http_json` decodes explicit byte responses as UTF-8 JSON and reports
invalid JSON for non-UTF-8 data.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.net.get(url, options?)` | url: string, options: dict | dict | GET request |
| `harness.net.post(url, body, options?)` | url: string, body: string or bytes, options: dict | dict | POST request |
| `harness.net.put(url, body, options?)` | url: string, body: string or bytes, options: dict | dict | PUT request |
| `harness.net.patch(url, body, options?)` | url: string, body: string or bytes, options: dict | dict | PATCH request |
| `harness.net.delete(url, options?)` | url: string, options: dict | dict | DELETE request |
| `harness.net.request(method, url, options?)` | method: string, url: string, options: dict | dict | Generic HTTP request |
| `harness.net.download(url, dst_path, options?)` | url: string, dst_path: string, options: dict | dict | Stream a response body to a file |
| `harness.net.egress_policy(config)` | config: dict | dict | Install this Harness's destination policy for HTTP, SSE, WebSocket, and connector outbound calls, including DNS-resolved private-address blocking |
| `harness.system.security_policy(config)` | config: dict | dict | Install the prompt-injection defense policy (spotlighting of untrusted output + lethal-trifecta gate + MCP schema pinning + `local-ml` injection detection). See `std/security`. |
| `harness.net.server_tls_plain()` | none | dict | Build HTTP-server TLS config for intentional cleartext/local listener mode |
| `harness.net.server_tls_edge(options?)` | options: dict | dict | Build HTTP-server TLS config for edge-terminated HTTPS; local listener stays plain and HSTS is enabled by default |
| `harness.net.server_tls_pem(cert_path, key_path)` | cert_path: string, key_path: string | dict | Build in-process HTTPS config from PEM files; missing files throw before startup |
| `harness.net.server_tls_self_signed_dev(hosts?)` | hosts: string or list | dict | Generate a self-signed development cert/key config for local HTTPS testing. HSTS is disabled |
| `harness.net.server_security_headers(tls_config)` | tls_config: dict | dict | Return TLS-aware response headers such as `strict-transport-security`; edge and PEM modes enable HSTS by default, plain and self-signed dev do not |
| `harness.net.session(options?)` | options: dict | string | Create a reusable host-managed HTTP client/session handle |
| `harness.net.session_request(session, method, url, options?)` | session: string, method: string, url: string, options: dict | dict | Run an HTTP request through a reusable session |
| `harness.net.session_close(session)` | session: string | bool | Close a reusable HTTP session handle |
| `harness.net.stream_open(url, options?)` | url: string, options: dict | string | Open a streaming HTTP response handle |
| `harness.net.stream_read(stream, max_bytes?)` | stream: string, max_bytes: int | bytes or nil | Read the next response chunk |
| `harness.net.stream_info(stream)` | stream: string | dict | Return `{status, headers, ok}` for an open stream |
| `harness.net.stream_close(stream)` | stream: string | bool | Close a streaming HTTP response handle |
| `harness.net.sse_connect(method, url, options?)` | method: string, url: string, options: dict | string | Open an SSE/Streamable HTTP receive handle |
| `harness.net.sse_receive(stream, timeout_ms?)` | stream: string, timeout_ms: int | dict or nil | Receive one SSE event with timeout/backpressure |
| `harness.net.sse_close(stream)` | stream: string | bool | Close an SSE handle |
| `sse_event(event, options?)` | event: any, options: dict | string | Format a server-sent event frame |
| `harness.net.sse_server_response(options?)` | options: dict | dict | Create a `text/event-stream` response handle |
| `harness.net.sse_server_send(stream, event, options?)` | stream: string or dict, event: any, options: dict | bool | Write one event frame to a server SSE response |
| `harness.net.sse_server_heartbeat(stream, comment?)` | stream: string or dict, comment: string | bool | Write an SSE comment/heartbeat frame |
| `harness.net.sse_server_flush(stream)` | stream: string or dict | bool | Flush pending server SSE frames when the client is still connected |
| `harness.net.sse_server_status(stream)` | stream: string or dict | dict | Inspect buffered event count, close, cancel, and disconnect state |
| `harness.net.sse_server_disconnected(stream)` | stream: string or dict | bool | Return whether the mock/client side disconnected |
| `harness.net.sse_server_cancelled(stream)` | stream: string or dict | bool | Return whether the response was cancelled |
| `harness.net.sse_server_cancel(stream, reason?)` | stream: string or dict, reason: string | bool | Mark the response cancelled and closed |
| `harness.net.sse_server_close(stream)` | stream: string or dict | bool | Close a server SSE response |
| `harness.testing.sse_server_mock_receive(stream)` | stream: string or dict | dict | Deterministically read the next buffered server SSE frame in tests |
| `harness.testing.sse_server_mock_disconnect(stream)` | stream: string or dict | bool | Simulate a client disconnecting from a server SSE response |
| `harness.net.websocket_connect(url, options?)` | url: string, options: dict | string | Open a WebSocket client handle |
| `harness.net.websocket_server(bind?, options?)` | bind: string, options: dict | dict | Start a host-managed WebSocket server and return `{id, addr, url}` |
| `harness.net.websocket_route(server, path, options?)` | server: string or dict, path: string, options: dict | bool | Register an HTTP upgrade route on a WebSocket server |
| `harness.net.websocket_accept(server, timeout_ms?)` | server: string or dict, timeout_ms: int | dict or nil | Accept one upgraded connection and return its socket handle plus peer metadata |
| `harness.net.websocket_send(socket, message, options?)` | socket: string, message: string or bytes, options: dict | bool | Send a WebSocket text/binary/ping/pong/close message |
| `harness.net.websocket_receive(socket, timeout_ms?)` | socket: string, timeout_ms: int | dict or nil | Receive one WebSocket message with timeout/backpressure |
| `harness.net.websocket_close(socket)` | socket: string | bool | Close a WebSocket handle |
| `harness.net.server(options?)` | options: dict | dict | Create an in-process inbound HTTP server definition for host adapters or synthetic tests |
| `harness.net.server_route(server, method, path_template, handler, options?)` | server: dict/string, method: string, path_template: string, handler: closure, options: dict | dict | Register a route. Templates support `{name}` and `:name` path params |
| `harness.net.server_before(server, handler)` | server: dict/string, handler: closure | dict | Register before middleware. Return a request to continue or a response dict to short-circuit |
| `harness.net.server_after(server, handler)` | server: dict/string, handler: closure | dict | Register after middleware. Receives `(response, request)` and may return a replacement response |
| `harness.net.server_request(server, request)` | server: dict/string, request: dict | dict | Dispatch a synthetic or host-adapted request through the server |
| `harness.net.server_test(server, request)` | server: dict/string, request: dict | dict | Alias for `http_server_request`, intended for script-level tests |
| `harness.net.server_set_ready(server, ready)` | server: dict/string, ready: bool | bool | Set the server readiness gate used by request dispatch |
| `harness.net.server_readiness(server, handler)` | server: dict/string, handler: closure | dict | Register a readiness callback for `http_server_ready` |
| `harness.net.server_ready(server)` | server: dict/string | bool | Return readiness, invoking the readiness callback when present |
| `harness.net.server_on_shutdown(server, handler)` | server: dict/string, handler: closure | dict | Register a shutdown lifecycle callback |
| `harness.net.server_shutdown(server)` | server: dict/string | bool | Mark the server shut down and run shutdown callbacks |
| `http_response(status, body?, headers?)` | status: int, body: any, headers: dict | dict | Build a response dict |
| `http_response_text(text, options?)` | text: any, options: dict | dict | Build a text response. Options include `status` and `headers` |
| `http_response_json(value, options?)` | value: any, options: dict | dict | Build a JSON response with a JSON content type |
| `http_response_bytes(bytes, options?)` | bytes: bytes/string, options: dict | dict | Build a bytes response |
| `http_header(headers_or_message, name)` | headers/request/response: dict, name: string | string or nil | Read a header case-insensitively from a header dict, request, or response |
| `harness.net.websocket_server_close(server)` | server: string or dict | bool | Stop a WebSocket server handle |

`http_get/post/put/patch/delete/request/session_request` return
`{status: int, headers: dict, body: string, ok: bool, final_url: string}`.
`http_download` returns `{bytes_written, status, headers, ok}`.
Options: `timeout_ms` (alias `timeout`, both in ms), `total_timeout_ms`,
`connect_timeout_ms`, `read_timeout_ms`, `retry: {max, backoff_ms}`,
legacy aliases `retries` / `backoff`, optional `retry_on` (status list),
optional `retry_methods` (defaults to `GET`, `HEAD`, `PUT`, `DELETE`,
`OPTIONS`), `headers` (dict), `query` (dict; nil values omitted and other
values stringified), `auth` (string or `{bearer: "token"}` or
`{basic: {user, password}}`), `follow_redirects` (bool),
`max_redirects` (int), `body` (string), `multipart`
(`list<{name, value|value_base64|path, filename?, content_type?}>`),
`proxy` (string or `{url, no_proxy?}`), `proxy_auth` (`{user, pass}`),
`tls` (`{ca_bundle_path?, client_cert_path?, client_key_path?, client_identity_path?, pinned_sha256?}`),
and `decompress` (bool, default `true`). `timeout_ms` and `total_timeout_ms`
apply per attempt.
HTTPS, SSE, and `wss://` connections verify servers against the operating
system's certificate store: Keychain on macOS, the Windows certificate store,
and the system CA bundle on Linux (`SSL_CERT_FILE` or `SSL_CERT_DIR` override
its location). `tls.ca_bundle_path` adds roots to that store rather than
replacing it. A Linux container image therefore needs the `ca-certificates`
package or an `SSL_CERT_FILE` bundle.
Retryable responses default to `408`, `429`, `500`, `502`, `503`, and
`504`; `Retry-After` is honored on `429` and `503` when retries are
enabled. Throws on network errors. `harness.net.request(..., {session: handle})`
routes through an existing session when one is provided. `http_post`,
`http_put`, and `http_patch` accept an options dict as the second argument
when you want to send multipart without a separate string body.

`harness.net.egress_policy({allow, deny, default, block_private,
allow_loopback})` installs an outbound destination policy before that Harness
opens real connections. The host seeds each root Harness from its run
environment; `harn test` gives every pipeline an isolated root, including with
`--parallel`. Rules accept exact hosts (`api.example.com`),
suffix wildcards (`*.example.com`), IP literals or CIDR ranges
(`127.0.0.0/8`), and optional port restrictions (`api.example.com:443`). Deny
rules override allow rules; `default: "deny"` turns the policy into an
allowlist.

`block_private: "private"` blocks loopback, RFC 1918, link-local and cloud
metadata addresses, multicast, documentation, CGNAT, benchmark, and equivalent
IPv6 ranges after DNS resolution and again at connect time. Under default
`harn run`, this private-address guard is on unless the policy explicitly sets
`block_private: "off"`. `allow_loopback: true` opens only loopback addresses;
metadata and other private ranges remain blocked.

Operators can seed the same policy without editing scripts via comma-separated
`HARN_EGRESS_ALLOW`, `HARN_EGRESS_DENY`, `HARN_EGRESS_DEFAULT=deny`,
`HARN_EGRESS_BLOCK_PRIVATE=private|off`, and `HARN_EGRESS_ALLOW_LOOPBACK=1`.
Environment policy is installed first; a subsequent
`harness.net.egress_policy(...)` call fails rather than replacing it. Each
`harn test` pipeline receives its own deterministic environment-derived
policy.
Under default `harn run`, the worktree sandbox denies network side effects
before destination policy is consulted; use
`--allow-http-read` for direct HTTP reads with destination policy and child
network denial. Network-enabled host policies may also install a destination
policy through `harness.net.egress_policy(...)`.

For reusable helpers, prefer capability attenuation over mutating the root
policy: construct a `NetPolicy` from `std/net_policy`, call
`harness.with_net_policy(policy)`, and pass the resulting Harness or its
`restricted.net` handle inward. A helper that receives the narrowed
`HarnessNet` cannot reach filesystem, process, LLM, or other ungranted
capabilities. Bare strings in an attenuated policy represent domains, wildcard
domains, or CIDR ranges. Use the typed `host(name, ports)` constructor when a
rule must restrict ports.

```harn
import { host } from "std/net_policy"

pipeline main(harness: Harness) {
  const restricted = harness.with_net_policy({
    allow: [
      host("api.example.com", [443]), "*.trusted.example", "10.0.0.0/8",
    ],
    deny: ["blocked.trusted.example"],
    default: "deny",
  })

  const response = restricted.net.get("https://api.example.com/v1/status")
  restricted.stdio.log(response.status)
}
```

Blocked attempts throw `{type: "EgressBlocked", category:
"egress_blocked", host, port, reason, url}` and append an
`egress.blocked` event to `connectors.egress.audit` when an event log is
active. The same policy is checked by `http_request` and friends,
`http_session_request`, `http_stream_open`, `http_download`, `sse_connect`,
`websocket_connect`, and Rust-backed `connector_call` clients.

`http_stream_open` uses the same request options as `http_request`. The
returned handle can be inspected with `http_stream_info`, drained with
repeated `harness.net.stream_read(stream, max_bytes)`, and closed explicitly with
`http_stream_close`. Reads return `bytes`; once the stream is exhausted they
return `nil`.

### std/web

Import deterministic web-source helpers with `import { ... } from "std/web"`.
They reuse the normal Harn HTTP stack, so egress policy, proxies, TLS options,
sessions, retries, and `http_mock` apply exactly as they do for
`http_request`. Sensitive request headers and query params remain governed by
the HTTP mock redaction rules; `std/web` adds source provenance but does not
log response bodies by itself.

| Function | Args | Returns | Description |
|---|---|---|---|
| `web_fetch(url, options?)` | url: string, options: dict | dict | Fetch a source and return `{ok, status, body, headers, content_type, etag, last_modified, fetched_at, cache_status, source_url, final_url, not_modified}` |
| `web_search(query, options?)` | query: string, options: dict | dict | Search curated docs/registry entries, a configured JSON API, provider-hosted result captures, or `HARN_WEB_SEARCH_URL`; returns normalized results with per-result provenance |
| `verify_imports(paths, options?)` | paths: string or list, options: dict | dict | Verify imports in source files against manifests, installed-package hints, registry evidence, symbol metadata, and package trust signals |
| `web_grounding_tools(registry?, options?)` | registry: tool registry or nil, options: dict | tool registry | Add read-only `web_search` and `verify_imports` tools with capability-gated model guidance |
| `web_parse_html(html, source_url?)` | html: string, source_url: string or nil | dict | Extract `{title, meta, canonical_url, links, tables, json_ld, text}` from deterministic HTTP-fetched HTML |
| `web_resolve_url(base_url, href)` | base_url: string, href: string | string or nil | Resolve a relative URL reference against a source URL |
| `web_origin_url(url, path?)` | url: string, path: string | string | Return the URL origin with a replacement path and no query or fragment. Relative paths are rooted at `/` |
| `robots_allowed(url, user_agent?, options?)` | url: string, user_agent: string, options: dict | bool | Check robots.txt using mocked or real HTTP. Missing/non-2xx robots files allow by default |
| `sitemap_urls(base_url, options?)` | base_url: string, options: dict | list of strings | Discover URLs from robots-advertised sitemaps or `/sitemap.xml` |
| `html_title/html_meta/html_links/html_tables/html_json_ld/html_text` | html: string, source_url?: string | value | Convenience projections over `web_parse_html` |

`web_fetch` accepts normal `http_request` options directly, or an explicit
`http_options` dict. Passing `store` from `std/cache` enables recurring
conditional fetches: cached `ETag` and `Last-Modified` values become
`If-None-Match` and `If-Modified-Since` request headers, and a 304 response
returns the cached body with `cache_status: "not_modified"`. Pass `previous`
to use a prior envelope without a cache store, `cache_key` to override the
cache key, `conditional: false` to suppress conditional headers, and
`fetched_at` to pin deterministic fixture timestamps. The default cache key is
method plus the effective request URL after `query` options are applied, so
distinct query variants do not share a cached envelope.

`web_search` is provider-agnostic. Pass `index` or `results` for deterministic
curated entries, `api` for a JSON search service fetched through `web_fetch`,
`provider_results` to normalize externally captured hosted-search results, or
configure `HARN_WEB_SEARCH_URL` for process-level search. Each result includes
`title`, `url`, `snippet`, `source_url`, ranking metadata, and a `provenance`
record with backend id, evidence type, score, source URL, and trust metadata
when available. Result envelopes expose only public backend metadata; configured
API request headers and bodies are not echoed back.

`verify_imports` scans Python, JavaScript/TypeScript, Rust, and Harn imports.
It resolves packages from nearby `package.json`, `pyproject.toml`,
`requirements*.txt`, and `Cargo.toml` manifests, optional
`installed_packages`, and optional registry entries with `symbols`,
`source_url`, `trust_score`, `first_seen`, or `published_at`. The return status
is `pass`, `warn`, or `fail`; `package_not_found` and `symbol_not_found` are
blocking unresolved findings, while `low_trust_package`, `fresh_package`, and
`symbol_unverified` are warnings intended to force a lookup before coding
continues.

`robots_allowed` implements a deterministic robots subset for source-ingest
workflows: exact user-agent groups take precedence over wildcard groups,
multiple matching groups at the same specificity are combined, and
Allow/Disallow decisions use longest-prefix matching with Allow winning ties.

```harn
import { mem_cache } from "std/cache"
import {
  verify_imports,
  web_fetch,
  web_parse_html,
  web_search,
  robots_allowed,
  sitemap_urls,
} from "std/web"

const store = mem_cache({namespace: "weekly-doc-monitor"})
const page = web_fetch("https://docs.example.com/models", {store: store})
if page.cache_status != "not_modified" && robots_allowed(page.final_url) {
  const parsed = web_parse_html(page.body, page.final_url)
  harness.stdio.log(parsed.title)
  harness.stdio.log(sitemap_urls(page.final_url))
}

const docs = web_search("fastapi dependency injection", {
  index: [
    {
      title: "FastAPI Dependencies",
      url: "https://fastapi.tiangolo.com/tutorial/dependencies/",
      source_type: "docs",
      authority: true,
    },
  ],
})
const imports = verify_imports("app.py", {
  registry: [
    {ecosystem: "python", name: "fastapi", symbols: ["FastAPI"]}
  ],
})
```

HTTP server TLS helper builtins only describe listener/security policy. Runtime
hosts such as `harn serve` consume the same modes: `plain` for deliberate
cleartext, `edge` when a proxy/load balancer terminates public TLS, `pem` for
in-process HTTPS with certificate/key files, and `self_signed_dev` for local
HTTPS testing. `harness.net.server_security_headers(...)` emits HSTS for edge and PEM
configs so edge-terminated deployments can still set browser-facing security
headers from the Harn layer; it deliberately omits HSTS for plain and
self-signed dev configs.

Transport handles are strings owned by the VM host. Rust keeps responsibility
for TCP/TLS/socket lifecycle, HTTP pooling, HTTP-to-WebSocket upgrade handling,
SSE/WebSocket protocol parsing, backpressure, receive timeouts, cancellation by
dropping/closing handles, and resource limits. Connector packages should use
`sse_receive`, `websocket_accept`, and `websocket_receive` as pull-based loops;
each call reads at most one event/message and returns `{type: "timeout"}` on
timeout or `nil` after close.

SSE events return `{type: "open"}` or `{type: "event", event, data, id,
retry_ms}`. WebSocket receives return `{type: "text", data}`, `{type:
"binary", data_base64}`, `{type: "ping", data_base64}`, `{type: "pong",
data_base64}`, `{type: "close", code?, reason?}`, or `{type: "timeout"}`.
Options include `max_events`/`max_messages` and `max_message_bytes`. WebSocket
server route options also include `auth: {bearer: "token"}` and
`idle_timeout_ms`; unauthorized or unregistered upgrade paths are rejected
during the HTTP upgrade. Server outbound backpressure is explicit:
`send_buffer_messages` bounds queued server-to-client frames, and
`websocket_send` throws when that queue is full. `websocket_connect` accepts
`headers` and `auth: {bearer: "token"}` options for clients that need upgrade
metadata.

Minimal inbound echo:

```harn
pipeline websocket_echo(harness: Harness) {
  const server = harness.net.websocket_server("127.0.0.1:8787", {})
  harness.net.websocket_route(
    server,
    "/acp",
    {auth: {bearer: harness.env.get("ACP_TOKEN")}},
  )

  while true {
    const accepted = harness.net.websocket_accept(server, 30000)
    if accepted == nil || accepted?.type == "timeout" {
      continue
    }
    const conn = accepted ?? {}

    const frame = harness.net.websocket_receive(conn, 30000) ?? {}
    if frame?.type == "text" {
      harness.net.websocket_send(conn, frame.data, {})
    }
    harness.net.websocket_close(conn)
  }
}
```

### Inbound HTTP server primitives

The server builtins define a Harn-native request router without binding a
socket themselves. A host adapter can translate real HTTP requests into
`harness.net.server_request(...)`; tests can use the same path with
`harness.net.server_test(...)`.

Requests passed to route handlers include:

- `method`, `path`, `path_params`/`params`, `query`, and normalized lowercase
  `headers`
- `body` as text plus `raw_body` bytes when retained
- `body_bytes`, `remote_addr`, and `client_ip`

`harness.net.server({max_body_bytes, retain_raw_body, ready})` sets defaults.
Routes can override `max_body_bytes` and `retain_raw_body`. Body-limit
rejections return status `413` before middleware or handlers run.

Minimal webhook example:

```harn
pipeline default(harness: Harness) {
  const server = harness.net.server({
    max_body_bytes: 1048576, retain_raw_body: true,
  })

  harness.net.server_before(server, { req ->
    if http_header(req, "origin") != nil {
      return http_response_text(
        "browser origins are rejected", {status: 403},
      )
    }
    req
  })

  harness.net.server_after(server, { response, _req ->
    response + {
      headers: response.headers + {
        ["strict-transport-security"]: "max-age=31536000",
      },
    }
  })

  harness.net.server_route(
    server, "POST", "/hooks/{tenant}/{trigger}", { req ->
      const signature = http_header(req, "x-hub-signature-256")
      const expected = "sha256="
        + hmac_sha256(
          harness.secrets.read("github/webhook-secret"), req.body,
        )
      if signature != expected {
        return http_response_text("invalid signature", {status: 401})
      }

      const payload = json_parse(req.body)
      trigger_fire("github-webhook", {
        tenant: req.path_params.tenant,
        trigger: req.path_params.trigger,
        payload: payload,
        raw_body: req.raw_body,
        client_ip: req.client_ip,
      })
      http_response_json(
        {accepted: true}, {status: 202, headers: {["retry-after"]: "0"}},
      )
    })

  const probe = harness.net.server_test(server, {
    method: "POST",
    path: "/hooks/acme/push",
    headers: {["x-hub-signature-256"]: "sha256=..."},
    body: "{\"ok\":true}",
    client_ip: "203.0.113.10",
  })
  harness.stdio.log(probe.status)
}
```

### Server-side SSE primitives

Server-side SSE responses are VM-owned handles. `harness.net.sse_server_response()` returns
`{id, type: "sse_response", status, headers, body: nil, streaming: true}` with
`content-type: text/event-stream; charset=utf-8`, `cache-control: no-cache`,
`connection: keep-alive`, and `x-accel-buffering: no` unless overridden.
`harness.net.sse_server_send()` formats fields as UTF-8 SSE lines: `event`, `id`, `retry`
or `retry_ms`, and multi-line `data`. `harness.net.sse_server_heartbeat()` writes comment
frames. `max_event_bytes` rejects oversized frames before buffering, and
`max_buffered_events` rejects writes when the client is not draining quickly
enough. `harness.net.sse_server_flush()` reports whether the stream is still writable after
marking currently buffered events flushed. Writes return `false` after close,
cancel, or disconnect. Use `harness.net.sse_server_status()`, `harness.net.sse_server_disconnected()`,
and `harness.net.sse_server_cancelled()` to observe shutdown state.

```harn
pipeline progress_stream(harness: Harness, task) {
  const stream = harness.net.sse_server_response({max_event_bytes: 4096})
  harness.net.sse_server_send(
    stream, {event: "progress", id: "1", data: "queued"},
  )
  harness.net.sse_server_heartbeat(stream, "still working")
  harness.net.sse_server_send(
    stream, {event: "progress", id: "2", data: "done"},
  )
  harness.net.sse_server_flush(stream)
  return stream
}
```

### Mock HTTP

For testing pipelines that make HTTP calls without hitting real servers.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `http_mock(method, url_pattern, response)` | method: string, url_pattern: string, response: dict | nil | Register a mock. Use `*` in url_pattern for glob matching (supports multiple `*` wildcards, e.g., `https://api.example.com/*/items/*`). `response` may be a single `{status, body, headers}` dict or `{responses: [...]}` to script retries. |
| `http_mock_clear()` | none | nil | Clear all mocks and recorded calls |
| `http_mock_calls(options?)` | options: dict | list | Return list of `{method, url, headers, body}` for all intercepted calls. Header names are normalized to lowercase. Sensitive request headers and query parameters are redacted by default; pass `{redact_sensitive: false}` or `{include_sensitive: true}` to inspect raw values in tests. |
| `sse_mock(url_pattern, events_or_config)` | url_pattern: string, events_or_config: list or dict | nil | Register an in-process SSE stream mock. Events may be strings or `{event, data, id?, retry_ms?}` dicts. |
| `websocket_mock(url_pattern, messages_or_config)` | url_pattern: string, messages_or_config: list or dict | nil | Register an in-process WebSocket mock. Messages may be strings/bytes or `{type, data}` dicts; `{messages: [...], echo: true}` enables echoing sends. |
| `transport_mock_calls()` | none | list | Return recorded mocked SSE/WebSocket connect/send/close calls |
| `transport_mock_clear()` | none | nil | Clear mocked SSE/WebSocket transports and recorded calls |

```harn
http_mock("GET", "https://api.example.com/users", {
  responses: [
    {status: 429, headers: {"retry-after": "0"}},
    {status: 200, body: "{\"users\": [\"alice\"]}", headers: {}},
  ]
})
const resp = harness.net.get("https://api.example.com/users", {
  retry: {max: 1, backoff_ms: 0}
})
assert_eq(resp.status, 200)
```

Mocks match and record the final request URL after `query` options are appended:

```harn
http_mock("GET", "https://api.example.com/users?limit=2", {status: 200})
harness.net.get("https://api.example.com/users", {
  headers: {Authorization: "Bearer test-token"},
  query: {limit: 2},
})
const call = http_mock_calls({redact_sensitive: false})[0]
assert_eq(call.url, "https://api.example.com/users?limit=2")
assert_eq(call.headers.authorization, "Bearer test-token")
```

```harn
const stream = harness.net.stream_open(
  "https://example.com/archive.tar.gz", {
    decompress: false,
    connect_timeout_ms: 5000,
    read_timeout_ms: 30000,
  })
const meta = harness.net.stream_info(stream)
const chunk = harness.net.stream_read(stream, 65536)
harness.net.stream_close(stream)
```

## Postgres

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.postgres.pool(source, options?)` | source: string or dict, options: dict | dict | Open a pooled Postgres connection |
| `harness.postgres.connect(source, options?)` | source: string or dict, options: dict | dict | Open a single-connection Postgres pool |
| `pg_query(handle, sql, params?)` | handle: dict, sql: string, params: list | list | Run a parameterized query and return decoded rows |
| `pg_query_one(handle, sql, params?)` | handle: dict, sql: string, params: list | dict or nil | Return the first decoded row, or nil when no row matches |
| `pg_execute(handle, sql, params?)` | handle: dict, sql: string, params: list | dict | Execute a parameterized statement and return `{rows_affected}` |
| `pg_transaction(pool, callback, options?)` | pool: dict, callback: closure, options: dict | any | Run a closure with a transaction handle, commit on success, rollback on throw |
| `pg_close(pool)` | pool: dict | bool | Close and unregister a pool |
| `pg_stmt_cache_clear(pool)` | pool: dict | dict | Clear prepared-statement caches on idle primary and replica connections |
| `pg.jsonb.path(pool, document, jsonpath)` | pool: dict, document: any, jsonpath: string | list | Run `jsonb_path_query` with bound operands |
| `pg.jsonb.merge(pool, left, right)` | pool: dict, left: any, right: any | any | Merge two JSONB values with Postgres `\|\|` semantics |
| `pg.jsonb.contains(pool, left, right)` | pool: dict, left: any, right: any | bool | Test JSONB containment with Postgres `@>` semantics |
| `harness.testing.pg_mock_pool(fixtures)` | fixtures: list | dict | Create a fixture-backed Postgres handle for tests |
| `pg_mock_calls(mock)` | mock: dict | list | Return recorded mock SQL calls |

Connection sources may be raw Postgres URLs, `env:NAME`, `secret:namespace/name`,
or `{url}`, `{env}`, or `{secret}` dictionaries. Pool options include
`max_connections`, `min_connections`, `acquire_timeout_ms`, `idle_timeout_ms`,
`max_lifetime_ms`, `ssl_mode`, `application_name`, and
`statement_cache_capacity`. Pool options also accept `replicas` and
`read_routing_policy`.

`pg_stmt_cache_clear(pool)` returns `{pools, connections_cleared,
connections_skipped}`. It does not close or recreate the pool; checked-out
connections are skipped so in-flight queries are not interrupted.

Use `params` for every dynamic value:

```harn
const rows = pg_query(
  db,
  "select id, payload from receipts where tenant_id = $1 and id"
    + " = $2::uuid",
  [tenant_id, receipt_id],
)
```

Rows decode into dictionaries. JSON/JSONB becomes Harn values; UUID, date,
time, timestamp, and timestamptz decode as strings; hstore, ranges, and
geometric types decode as structured dictionaries. Transaction `options` may
include `settings`, which are applied with transaction-local `set_config` for
RLS policies:

```harn
pg_transaction(db, { tx ->
  pg_execute(
    tx, "insert into event_log(tenant_id, kind) values ($1, $2)", [
      tenant_id,
      "receipt.created",
    ])
}, {settings: {"app.current_tenant_id": tenant_id}})
```

See [Postgres](./postgres.md) for the full persistence guide and mock fixture
examples.

## Interactive input

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.stdio.read_stdin()` | — | string or nil | Read the remaining stdin contents |
| `harness.stdio.is_stdin_tty()` / `harness.stdio.is_stdout_tty()` / `harness.stdio.is_stderr_tty()` | — | bool | Return whether the corresponding process stream is attached to a terminal |

Ambient stdio helpers were removed. Use `harness.stdio.print`,
`harness.stdio.println`, `harness.stdio.eprint`,
`harness.stdio.eprintln`, `harness.stdio.read_line`, and
`harness.stdio.prompt` from code that already has a `Harness` handle. Use
`harness.term.width()`, `harness.term.height()`, and
`harness.term.read_password(prompt?)` for terminal dimensions and no-echo
password input. For structured interactive input outside a harness entrypoint,
import `read_line`, `read_password`, `is_tty`, and `write_stderr` from
`std/io`.

## Privileged host wire and dynamic tools

`host_call` is not a user-script effect surface. It exists only inside modules
stamped as privileged wire artifacts by the host, and that provenance is checked
transitively across imports. Privileged modules cannot re-export closures that
recover `host_call`; only explicit capability values may cross into user code.
See [Host boundary](./host-boundary.md).

Ordinary scripts use the typed Harness projection:

| Operation | Source interface |
|---|---|
| Inspect the host manifest | `harness.runtime.host_capabilities()` |
| Test for an operation | `harness.runtime.host_has(capability, operation?)` |
| Discover bridge tools | `harness.tools.list_registered()` |
| Invoke a discovered bridge tool | `harness.tools.invoke(name, args)` |
| Register deterministic test responses | `harness.testing.respond(...)` / `harness.testing.respond_error(...)` |
| Inspect deterministic calls | `harness.testing.calls()` |

These methods have typed contracts and resolved effect receipts. Tests configure
one Harness instance rather than mutating a process/thread registry.

## Git stdlib

The `git` namespace provides typed local repository operations over the
runtime command runner. These are local subprocess operations, not forge
connector calls. Every operation returns a `harn-stdlib-git-receipt-v1`
envelope with command args, working directory, status, exit category, output
refs, affected paths, agent identity, trace id, command-policy audit data, and
operation data. Receipts are appended to `stdlib.git.receipts`; each operation
also writes a TrustGraph record.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `git.status(repo)` | repo: path string or repo dict | `GitReceipt` | Run `git status --porcelain=v1 --branch` and return structured entries |
| `git.conflicts(repo)` | repo: path string or repo dict | `GitReceipt` | Return structured unmerged paths and conflict kinds where git exposes them |
| `git.fetch(repo, remote, refspecs)` | repo: path/dict, remote: string, refspecs: list of strings | `GitReceipt` | Fetch from an existing local remote configuration |
| `git.rebase(repo, base_ref)` | repo: path/dict, base_ref: string | `GitReceipt` | Rebase the current branch onto `base_ref`; treated as risky for approval/autonomy |
| `git.push(repo, remote, refspec, lease?)` | repo: path/dict, remote: string, refspec: string, lease: `{ref?, expected_oid}` or oid string | `GitReceipt` | Push a refspec. Force-with-lease requires an expected remote OID and fails with `lease_mismatch` if the remote advanced |
| `git.diff(repo, selector?)` | selector: range string, path list, or `{range?, paths?}` | `GitReceipt` | Return diff text for a range and/or paths |
| `git.merge_base(repo, left, right)` | left/right: refs | `GitReceipt` | Return the merge-base OID |
| `git.tag_list(repo, options?)` | options: `{pattern?, sort?}` | `GitReceipt` | Return local tags in structured `data.tags` |
| `git.describe(repo, options?)` | options: `{tags?, match?, rev?}` | `GitReceipt` | Return structured describe/tag/distance/SHA/dirty data |
| `git.ls_remote(repo, remote, options?)` | options: `{refs?, tags?, heads?}` | `GitReceipt` | Return structured remote ref/OID entries |
| `git.repo_discover(path)` | path: string | `GitReceipt` | Discover repository root/git-dir metadata |
| `git.worktree_create(repo, branch, path, options?)` | options: `{base_ref?, force?, detach?}` | `GitReceipt` | Create a worktree using argv-mode git |
| `git.worktree_remove(path, options?)` | options: `{force?}` | `GitReceipt` | Remove a worktree; missing paths return an idempotent `status: "no_op"` receipt |

Canonical builtin names are also registered as `git.repo.discover`,
`git.worktree.create`, and `git.worktree.remove`. The root aliases above are
the ergonomic Harn call surface for nested operations.

Import `std/git` for first-class Harn function wrappers around this namespace
plus local argv-mode helpers that are suitable as granular agent tools. The
receipt-producing wrappers (`git_status`, `git_diff`, `git_rebase`,
`git_push`, and worktree helpers) delegate to the audited builtins above. The
local command helpers (`git_run`, `git_current_branch`, `git_log`,
`git_switch`, `git_pull_ff_only`, `git_fetch`, `git_branch_list`, and
`git_remote_list`) run `git` through argv-mode `process.exec` with ambient git
environment overrides removed.

The facade exports `GitReceipt` plus operation-specific receipt and `data`
aliases for repository discovery, status, conflicts, diffs, merge bases, tags,
descriptions, remote refs, fetch, rebase, push, and worktree mutations. Their
versioned schema and operation literals are stable orchestration
discriminants; diagnostic policy/approval/output details may expand
additively.

`git_tools(process, registry?, options?)` builds a selected tool registry from those
functions. It defaults to read-only git inspection helpers and only exposes
checkout-changing helpers such as `git_switch` or `git_pull_ff_only` when they
are explicitly included in `enabled_tools`. It accepts the same Tool Vault
metadata knobs used by host tool helpers: `defer_loading`, `namespace`, and
per-tool `tool_config`.

For small/local models, `git_toolbox_tools(process, registry?, options?)` exposes a
compact two-tool surface: `find_git_tool` ranks available git operations with a
deterministic lexical scorer, and `run_git_tool` executes one returned operation
id. Mutating operations stay unavailable unless the toolbox is configured with
`include_mutations: true`.

## Command policy

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `command_policy(config)` | config: dict | dict | Normalize a command-runner policy with workspace roots, deterministic deny/approval rules, optional pre/post closures, and an optional `consent` gate |
| `harness.runtime.command_policy_push(policy)` | policy: dict | nil | Install a command policy for the current VM scope |
| `harness.runtime.command_policy_pop()` | — | nil | Remove the most recently installed command policy |
| `harness.runtime.with_autonomy_policy(policy, fn)` | policy: dict, fn: closure | whatever `fn` returns | Run `fn` with a scoped autonomy tier policy; side-effecting builtins are enforced by the VM |
| `harness.runtime.with_execution_policy(policy, fn)` | policy: dict, fn: closure | whatever `fn` returns | Run `fn` with a scoped capability policy; the policy is popped on success or throw |
| `harness.runtime.with_approval_policy(policy, fn)` | policy: dict, fn: closure | whatever `fn` returns | Run `fn` with a scoped tool approval policy; the policy is popped on success or throw |
| `harness.runtime.evaluate_approval_policy(policy, request)` | policy: explicit tool approval policy; request: tool_name, arguments, optional policy_decision, approval_request, repeat_count | Canonical approval decision and receipt | Pure evaluation through the same engine as VM tool dispatch; does not install policy or approve an execution |
| `harness.runtime.with_command_policy(policy, fn)` | policy: dict, fn: closure | whatever `fn` returns | Run `fn` with a scoped command policy; the policy is popped on success or throw |
| `harness.runtime.with_dynamic_permissions(policy, fn)` | policy: dict, fn: closure | whatever `fn` returns | Run `fn` with a scoped dynamic permission policy; the policy is popped on success or throw |
| `command_risk_scan(ctx)` | ctx: dict | dict | Run deterministic command-risk classification and return labels, confidence, rationale, and recommended action |
| `command_result_scan(ctx)` | ctx: dict | dict | Classify a command result envelope for unsafe output or audit annotations |
| `command_llm_risk_scan(ctx, options?)` | ctx: dict, options: dict | dict | Return the structured risk-scan helper shape with redacted options; deterministic fallback does not make network calls |

`evaluate_approval_policy` accepts an effective policy and a raw native-host
request. It returns `action` (`allow`, `ask`, or `deny`), `reason`, optional
`matched_rule` and `required_approval`, risk labels, optional denied paths and
network targets, and the existing `harn.permission_policy_decision.v1` receipt.
Missing tool names, non-object arguments, unknown policy/request fields, and
invalid field types raise an error. Hosts must treat evaluation failure as
unavailable permission, never as permission to execute. The call reads no
policy file, uses no provider or credential, and changes no ambient policy.

Install policies directly or pass them to `agent_loop` with
`command_policy: policy` / `policy: {command_policy: policy}`. Active policies
wrap `harness.process.*` calls: pre-hooks run before spawn, blocked
decisions return a `status: "blocked"` envelope without starting a child
process, post-hooks can annotate the command audit, and hook recursion is
denied unless `allow_recursive: true`. A `require_approval` risk class hard-denies
by default; when the policy carries a `consent` closure (the
`std/llm/tool_middleware::with_consent` prompt_fn contract — `true` /
`{decision: "approved"}` to allow, `false` / `{decision: "denied", reason?}` to
deny), that disposition instead routes through the consent gate: an approval lets
the command run, a denial returns a `status: "consent_denied"` envelope without
spawning. The consent closure receives the command context enriched with
`consent.reason` and `consent.risk_labels` (the deterministic classification) and
may call `harness.interaction.request_approval` /
`harness.interaction.ask_user` to block on a human.

An embedder's privileged command-policy hook may also call
`host_call("permission.request", ...)` while a tool is running. This consent
operation uses the policy hook's authority; direct tool-handler calls and other
host operations remain restricted.

The never-approvable command floor runs before consent. It blocks fork bombs;
`git reset --hard`, `git clean -fd`, and force-pushes, including `--mirror` and
`+ref` refspecs; recursive deletion of the
project or paths outside it; `dd of=…`; filesystem formatting;
`chmod -R 000`; and shell redirection or zero-size truncation of literal targets
when no execution root is known. With a known execution root, file writes follow
ordinary command-write permissions even when Git tracks the file. Dynamic shell
targets remain outside this static floor; quoted metacharacters are literal
filenames, not expansions. Writes still receive the normal write-intent
classification, so policy can deny them or require consent.
Pathname patterns expand in shell command arguments. For redirects, the selected
noninteractive `sh` treats patterns as literal names; Bash and Zsh may expand them.
The scanner retains that shell identity through explicit shell wrappers.
Blocked commands return `status: "blocked"` without starting a child process.

Consent and audit context include `invocation.argv` and `invocation.cwd` from
the executor's retained preparation. `active_cwd` and `request.cwd` use that
same canonical launch directory, including sandbox-selected inheritance.
Rewrites prepare and assess a new invocation before requesting fresh consent.
The native and host-library runners consume these retained values.

Command scans report `execution_syntax_complete` separately from
`io_coverage.complete`. Shell stages have a nullable `cwd`; `null` means the
scanner hasn't established that stage's directory. A remote executor's
filesystem isn't available to the VM scanner, so its I/O coverage remains
unmeasured. With a command policy installed, `executor_io_unmeasured` requires
consent even when syntax is resolved. Inspection-only preflight has no bound
`invocation`. See
[Prepared process execution](bridge-protocol.md#prepared-process-execution)
for the host migration contract.
Pushes that delete a remote ref (`--delete`, `--prune`, or a `:ref` refspec)
are not on the floor. They carry the `git_force_push` risk label along with
force-pushes, so policy can deny them or require consent.

The scanner follows quoted and chained commands, including commands nested
under `bash -c` and common wrappers such as `sudo`, `env`, and `timeout`.
Configuration cannot approve a command rejected by this floor. Add other risk
labels to the same tier with `deny_labels`; use `require_approval` for labels a
user may approve.

Trusted host integrations may attach a `sealed_dispatch` record to a command
policy when one exact, host-predeclared command must retain bounded fixture-write
authority. The record uses schema `harn.command_policy.sealed_dispatch.v1`,
`source: "host"`, non-empty intent plus `blake3:` lease/plan fingerprints,
`sha256:` workspace-root and trimmed-command fingerprints, a `binding_sha256`,
and a non-empty subset of `execution_semantics_unresolved`, `outside_workspace`,
and `write_intent` in `allow_risk_labels`. The binding hashes those fields in
that order, with sorted labels comma-joined and all fields newline-joined. Harn
revalidates the binding, exact command, and one active workspace root before
suppressing only the named labels. A pre-hook rewrite is revalidated. The
catastrophic floor, deny patterns, deny labels, and every unrelated approval
label remain active. A `sealed_dispatch` key in `process.exec` request arguments
has no authority; only the installed policy can carry the seal.

## Async and timing

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.clock.sleep_ms(duration)` | duration: int (ms) or duration literal | nil | Pause execution |

## Durable agent channels

Durable channels publish structured agent/runtime facts into the active event
log instead of an in-process `channel(...)` handle. Use them when a fact should
be visible to trigger orchestration, later workers, or audit readers.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.channels.append(name, payload, options?)` | name: string, payload: any, options: `{id?: string, scope?: "session" \| "pipeline" \| "tenant" \| "org", tenant_id?: string, session_id?: string, pipeline_id?: string, ttl?: duration}` | dict | Append a durable channel event and return `{event_id, id, name_resolved, scope, scope_id, emitted_at, emitted_by, retention, duplicate}`. Bare names default to tenant scope. Reusing the same `id` on the same resolved channel is a no-op and returns the original `event_id`. |
| `harness.channels.events(name, options?)` | name: string, options: `{scope?: string, from_cursor?: int, cursor?: int, limit?: int}` | list | Read stored channel events for the resolved channel, oldest first. Intended for tests, diagnostics, and local orchestration inspection. |
| `harness.channels.subscribe(name, options?)` | name: string, options: `{scope?: string, from_cursor?: int, cursor?: int}` | stream | Subscribe to events for the resolved channel. Unlike raw `event_log.subscribe`, this resolves `session`, `pipeline`, and `tenant` scopes through the channel layer, so it observes the same log that `emit_channel` writes. |
| `harness.channels.consumer_cursor(name, consumer_id, options?)` | name: string, consumer_id: string, options: `{scope?: string}` | int or nil | Return the last acknowledged event cursor for one consumer on the resolved channel, or `nil` before that consumer has acknowledged anything. |
| `harness.channels.ack(name, consumer_id, cursor, options?)` | name: string, consumer_id: string, cursor: int, options: `{scope?: string}` | dict | Persist one consumer's acknowledged cursor for the resolved channel without deleting events for other consumers. |

Channel names resolve to `scope:scope_id:name`. Bare
`harness.channels.append("pr.merged", payload)` resolves to
`tenant:<current-or-default-tenant>:pr.merged`. Prefixes select a scope:
`session:foo`, `pipeline:foo`, `tenant:foo`, `tenant:<tenant_id>:foo`, and
`org:<org_id>:foo`. Session events are retained in the current process,
pipeline and tenant events use the active durable event log, and org-scoped
channels currently fail with `HARN-CHN-002` until org grants are available.
Every stored event includes a signed `emitted_at` timestamp, `emitted_by`, the
fully resolved name, any available `pipeline_id`, `session_id`, or `tenant_id`,
and `ttl_ms` when `options.ttl` is provided.

The resolver enforces a four-tier hierarchy (`session` < `pipeline` < `tenant`
< `org`) deterministically. Cross-scope isolation is automatic: distinct
`tenant_id`, `session_id`, or `pipeline_id` values resolve to distinct topics,
so a reader against a different scope id sees an empty view. Diagnostic codes
emitted by the resolver:

| Code | When |
|---|---|
| `HARN-CHN-001` | `pipeline:` scope used outside any pipeline context. |
| `HARN-CHN-002` | Cross-tenant emit without a grant, or `org:` scope (disabled in v1). |
| `HARN-CHN-003` | Malformed channel name, scope prefix, or scope id. |
| `HARN-CHN-004` | Scope ambiguous — explicit `options.session_id` or `options.pipeline_id` conflicts with the active runtime context. |

## Concurrency primitives

### Channels

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.channel(name?)` | name: string (default `"default"`) | dict | Create a channel with `name`, `type`, and `messages` fields |
| `harness.runtime.send(ch, value)` | ch: channel, value: any | bool | Send a value to a channel. Throws `ChannelClosed` after close |
| `harness.runtime.receive(ch)` | ch: channel | any | Receive a value from a channel. Blocks until data is available; after close, drains buffered values then throws `ChannelClosed` |
| `harness.runtime.close_channel(ch)` | ch: channel | nil | Close a channel, wake waiters, and prevent further sends |
| `harness.runtime.try_receive(ch)` | ch: channel | any or nil | Non-blocking receive. Returns nil if no data available |
| `harness.runtime.select(ch1, ch2, ...)` | channels: channel | dict or nil | Wait for data on any channel. Returns `{index, value, channel}` for the first ready channel, or nil if all closed |
| `harness.runtime.channel_select(channels, timeout?)` | channels: list[channel], timeout: int or duration | dict or nil | Select over a channel list with an optional timeout |

### Supervisors

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.supervisor_start(spec)` | spec: dict | supervisor handle | Start a named supervisor with child `task` closures, child kinds, restart policy, and propagation strategy |
| `harness.runtime.supervisor_state(handle_or_id)` | handle or string | dict | Return supervisor children, status, restart counts, last errors, wait reasons, active leases, next restart times, and metrics |
| `harness.runtime.supervisor_events(handle_or_id)` | handle or string | list | Return lifecycle events for started, stopped, failed, restarted, suppressed, escalated, and shutdown activity |
| `harness.runtime.supervisor_metrics(handle_or_id)` | handle or string | dict | Return aggregate lifecycle counters |
| `harness.runtime.supervisor_wait(handle_or_id)` | handle or string | dict | Await the terminal lifecycle transition and return the final supervisor state |
| `harness.runtime.supervisor_stop(handle_or_id, timeout?)` | handle or string, duration | dict | Request cooperative child cancellation, wait for drain, then force-abort remaining children |

### Atomics

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.atomic(initial?)` | initial: any (default 0) | dict | Create an atomic value |
| `harness.runtime.atomic_get(a)` | a: dict | any | Read the current value |
| `harness.runtime.atomic_set(a, value)` | a: dict, value: any | int | Set value, returns previous value |
| `harness.runtime.atomic_add(a, delta)` | a: dict, delta: int | int | Add delta, returns previous value |
| `harness.runtime.atomic_cas(a, expected, new)` | a: dict, expected: int, new: int | bool | Compare-and-swap. Returns true if the swap succeeded |

## Persistent store

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.store_get(key)` | key: string | any | Retrieve value from store, nil if missing |
| `harness.runtime.store_set(key, value)` | key: string, value: any | nil | Store value, auto-saves to `.harn/store.json` |
| `harness.runtime.store_delete(key)` | key: string | nil | Remove key from store |
| `harness.runtime.store_list()` | none | list | List all keys (sorted) |
| `harness.runtime.store_save()` | none | nil | Explicitly flush store to disk |
| `harness.runtime.store_clear()` | none | nil | Remove all keys from store |

The store is backed by `.harn/store.json` relative to the script's
directory. The file is created lazily on first `store_set`. In bridge mode,
the host can override these builtins.

## LLM

See [LLM calls and agent loops](llm-and-agents.md) for full documentation.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.llm.call(prompt, system?, options?)` | prompt: string, system: string, options: dict | dict | Single LLM request. Returns `{text, model, provider, input_tokens, output_tokens, usage, prose, visible_text, blocks, transcript?, tool_calls?, stop_reason?, data?}`. Supports `budget: {max_cost_usd?, max_input_tokens?, max_output_tokens?, total_budget_usd?}` pre-flight checks and throws on transport / rate-limit / budget / schema-validation failures |
| `harness.llm.call_safe(prompt, system?, options?)` | prompt: string, system: string, options: dict | dict | Non-throwing envelope around `harness.llm.call`. Returns `{ok: bool, response: harness.llm.call result or nil, error: {category, kind, reason, message, provider?, model?, status?, retry_after_ms?} or nil}`. `error.category` is one of the [error categories](#error-categories) |
| `harness.llm.stream_call(prompt, system?, options?)` | prompt: string, system: string, options: dict | stream | Streaming LLM request. Returns `Stream<{delta, visible_delta, partial, role, stop_reason}>`; dropping the stream cancels the background request. Uses the same options as `harness.llm.call`; the `stream` option remains the transport toggle |
| `harness.llm.completion(prefix, suffix?, system?, options?)` | prefix: string, suffix: string, system: string, options: dict | dict | Text completion / fill-in-the-middle request. Returns the same result shape as `harness.llm.call` |
| `agent_loop(harness, prompt, system?, spec?)` | harness: `Harness`, prompt: string, system: string, spec: `AgentSpec` | `AgentResult` | Run the agent plane through typed setup, iteration, suspension, and finalization stages. `result.terminal.kind` is the stable completion decision, while `result.terminal.run_record_status` is its canonical persistence projection; transport status and stop-reason fields remain diagnostic data. Supports bounded execution, tools, cooperative suspension, daemon/idling behavior, context assembly, scratchpad management, progress events, and structured provider/tool failures. |
| `agent_progress(agent, input)` | agent: `HarnessAgent`, input: dict | nil | Emit a `progress_reported` agent event for the current session. `input` requires either `message: string` or `entries: [{content, status, priority?}]`; `replace` defaults to `true`, and `metadata` defaults to `{}` |
| `agent_parse_tool_calls(agent, text, tools?, tool_format?)` | agent: `HarnessAgent`, text: string, tools: registry or nil | dict | Parse tagged/text-mode tool calls into `{tool_calls, prose, canonical_text, protocol_violations, tool_parse_errors, done_marker}`; each protocol violation is `{kind, message, excerpt?, dropped_reason?}` |
| `agent_dispatch_tool_call(tools, call, registry?, options?)` | tools: `HarnessTools`, call: dict, registry: registry or nil, options: dict | dict | Dispatch one normalized tool call through the runtime parser/enforcement path and return `{ok, status, rendered_result, error_category, executor, ...}` |
| `agent_dispatch_tool_batch(tools, calls, registry?, options?)` | tools: `HarnessTools`, calls: list, registry: registry or nil, options: dict | list | Dispatch normalized tool calls through the host batch primitive and return one result envelope per call; a leading read-only run may execute in parallel |
| `harness.agent.daemon_spawn(config)` | config: dict | dict | Start a daemon-mode agent and return a daemon handle with persisted state + queue metadata |
| `harness.agent.daemon_trigger(handle, event)` | handle: dict or string, event: any | dict | Enqueue a durable FIFO trigger event for a running daemon; throws `VmError::DaemonQueueFull` on overflow |
| `harness.agent.managed_daemon_snapshot(handle)` | handle: dict or string | dict | Return the latest daemon snapshot plus live queue state (`pending_events`, `inflight_event`, counts, capacity) |
| `harness.agent.managed_daemon_wait(handle, min_iterations?, timeout_ms?)` | handle: typed daemon record or string, min_iterations: int, timeout_ms: int | typed daemon snapshot | Wait for an idle daemon with an empty trigger queue and a snapshot at or beyond the requested iteration; defaults to 0 iterations and 5000 ms, and throws on timeout or terminal daemon state |
| `harness.agent.daemon_stop(handle)` | handle: dict or string | dict | Stop a daemon and preserve queued trigger state for resume |
| `harness.agent.daemon_resume(path)` | path: string | dict | Resume a daemon from its persisted state directory |
| `external_agent_delegate(agent, random, target, task, options?)` | agent: `HarnessAgent`, random: `HarnessRandom`, target: string, task: string, options: dict | dict | Delegate to an open A2A external agent using `harn.external_agent.v1`; returns a checkpoint envelope before dispatch, enforces hard budget/idempotency capability checks, and normalizes completed work into reviewable handoff/diff artifacts |
| `harness.runtime.trigger_list()` | — | list | Return the live trigger registry snapshot as `list<TriggerBinding>` |
| `harness.runtime.trigger_register(config)` | config: dict | dict | Dynamically register a trigger and return its `TriggerHandle` |
| `harness.runtime.trigger_fire(handle, event)` | handle: dict or string, event: dict | dict | Fire a synthetic event into a trigger and return a `DispatchHandle`; execution routes through the trigger dispatcher |
| `harness.runtime.trigger_replay(event_id)` | event_id: string | dict | Fetch a historical event from `triggers.events`, re-dispatch it through the trigger dispatcher, and thread `replay_of_event_id` through the returned `DispatchHandle` |
| `harness.runtime.trigger_inspect_dlq()` | — | list | Return the current DLQ snapshot as `list<DlqEntry>` with retry history and derived `error_class` |
| `harness.runtime.trigger_inspect_lifecycle(kind?)` | kind: string or nil | list | Return trigger lifecycle event-log records, optionally filtered by event kind |
| `harness.runtime.trigger_inspect_action_graph(trace_id?)` | trace_id: string or nil | list | Return streamed `observability.action_graph` records, optionally filtered to one trace id |
| `harness.runtime.trigger_test_harness(fixture)` | fixture: string or `{fixture: string}` | dict | Run a named trigger-system harness fixture and return a structured report. Intended for Rust/unit/conformance coverage of cron, webhook, retry, DLQ, dedupe, rate-limit, cost-guard, recovery, and dead-man-switch scenarios |
| `harness.runtime.handler_context()` | — | dict or nil | Return the active trigger dispatch context (`agent`, `action`, `trace_id`, `replay_of_event_id`, `autonomy_tier`, `trigger_event`) or `nil` outside dispatch |
| `harness.runtime.trust_record(agent, action, approver, outcome, tier)` | agent: string, action: string, approver: string or nil, outcome: string, tier: string | dict | Append a manual hash-chained `TrustRecord` to `trust_graph` and per-agent topics |
| `harness.runtime.trust_graph_record(decision)` | decision: dict | string | Append a hash-chained trust decision and return its `TrustEntryId` |
| `harness.runtime.trust_graph_query(agent, action)` | agent: string, action: string or nil | dict | Return a `TrustScore` summary and recommended capability policy for an agent/action pair |
| `harness.runtime.trust_graph_policy_for(agent)` | agent: string | dict | Return the capability policy derived from the agent's effective tier and trust history |
| `harness.runtime.trust_graph_verify_chain()` | none | dict | Verify the active trust graph hash chain and return `{verified, root_hash, errors, ...}` |
| `harness.runtime.trust_query(filters)` | filters: dict | list | Query trust-graph records by `agent`, `action`, `since`, `until`, `tier`, `outcome`, `limit`, and/or `grouped_by_trace` |
| `trust.query(filters)` | filters: dict | list | Query compact `TrustGraphRecord` rows by `actor`/`actor_id`/`agent`, `action`, `outcome`, `since`, `until`, `autonomy_tier_at_time`, and `limit` |
| `trust.record(decision)` | decision: dict | string | Append a trust decision and return its `TrustEntryId`; accepts `actor_id`, `action`, `approver`, `outcome`, `trace_id`, `autonomy_tier_at_time`, `evidence_refs`, `cost_usd`, and `metadata` |
| `trust.score(actor_id, action)` | actor_id: string, action: string or nil | dict | Return aggregate trust counters and the derived capability policy |
| `trust.policy_for(actor_id)` | actor_id: string | dict | Return only the derived capability policy |
| `trust.verify_chain()` | none | dict | Verify the underlying OpenTrustGraph hash chain |
| `harness.obs.llm_info()` | — | dict | Current LLM config: `{provider, model, api_key_set}` |
| `harness.runtime.introspection()` | — | dict | Full resolved runtime snapshot: `{provider, model, model_alias, family, tool_format, tier, context_window, runtime_context_window, capabilities, harn_version, harness}`. Fields stay `nil` until the first `harness.llm.call` on the thread; `harn_version` and `harness` are always populated. See [Runtime introspection tools](./stdlib/runtime-introspection.md) for the model-callable tool surface (`runtime_introspection_tools(reg)`). |
| `harness.obs.llm_usage()` | — | dict | Cumulative usage: `{input_tokens, output_tokens, total_duration_ms, call_count, total_calls}` |
| `harness.llm.resolve_model(alias)` | alias: string | dict | Resolve model alias or provider-prefixed selector to `{id, provider, alias, tool_format, tier, family, lineage}` via providers.toml |
| `harness.llm.execution_contract(selector)` | selector: string | dict | Resolve a model selector or throw before dispatch, then return secret-free route facts for durable receipts: `{schema, requested_model, alias_chain, resolved_provider, resolved_model, catalog_version, wire_model, tool_format, tier, family, lineage, generation_defaults}`. Only Harn-validated generation defaults are included; arbitrary operator route overlays are omitted. |
| `harness.llm.model_info(model)` | model: string | dict | Return resolved model/provider metadata plus normalized `family`/`lineage`, catalog entry, capabilities, API-key availability, and QC default |
| `harness.llm.model_ladder(name)` | name: string | dict/nil | Return one named catalog `[model_ladders.<name>]` row with its label and ordered route steps; unknown names return `nil` |
| `harness.llm.pick_model(target, options?)` | target: string, options: dict | dict | Resolve a model alias or tier to `{id, provider, tier}` |
| `harness.llm.complementary_reviewer(options)` | options: `{author_model, author_provider?, intent?, max_price_multiplier?, min_price_cap_per_mtok?, max_price_cap_per_mtok?}` | dict | Pick a different-family reviewer model for `review`, `critique`, or `plan_review`, returning the selected model, fallback reason when needed, and estimated incremental cost. The selector applies the relative price cap, raises it to the optional floor, then limits it to the optional ceiling; candidates without catalog pricing cannot pass a cap. |
| `harness.llm.escalation_target(options)` | options: `{primary: {model}, available_only?, max_price_multiple?, exclude?}` | dict | Pick the stronger catalog model to switch to after repeated verification failures. Returns a `models:` ladder step (`provider`, `model`, `label`, `family`) with `score` and `reasons`, or a `fallback_code` (`unknown_primary`, `no_stronger_model`, `all_excluded`, `no_model_within_price`, `no_available_credential`) and no `model`. `route_diagnostic` counts the catalog rows each rule rejected. `available_only` defaults to `true`. |
| `harness.llm.infer_provider(model_id)` | model_id: string | string | Infer provider from model ID (e.g. `"claude-*"` → `"anthropic"`) |
| `harness.llm.model_tier(model_id)` | model_id: string | string | Get capability tier: `"small"`, `"mid"`, or `"frontier"` |
| `harness.llm.healthcheck(provider?, options?)` | provider: string or `{provider, api_key?, model?}`, options: `{api_key?, model?}` or model string | dict | Validate a configured provider healthcheck. Returns `{provider, valid, message, metadata}`; `api_key` lets hosts validate a candidate key without first exporting it. For OpenAI-compatible `/models` healthchecks, passing a `model` (positional, `{model: "..."}`, or `{provider, model: "..."}`) verifies the selected model/alias is served and surfaces distinct `metadata.category` values such as `unreachable`, `bad_status`, `model_missing`, and `invalid_url` |
| `harness.llm.apply_reasoning_policy(opts)` | opts: dict | dict | Apply Harn's provider-aware `reasoning_policy` lowering to a `harness.llm.call` option dict, preserving caller-supplied `thinking` or `effort` |
| `harness.llm.rate_limit(provider, options?)` | provider: string, options: dict | int/nil/bool/dict | Set (`{rpm: N, tpm: N, input_tpm: N, output_tpm: N, concurrency: N}`), query legacy RPM, query rich details with `{details: true}`, or clear (`{rpm: 0}`) per-provider rate limits |
| `harness.llm.providers()` | — | list | List all configured provider names |
| `harness.llm.providers()` | — | list | Per-provider availability + credential snapshot: `[{name, available, credential_status}, ...]`. `credential_status` is one of `"ok"`, `"missing"`, `"not_required"`, `"deferred"`, `"needs_user_approval"` (a stored credential that only a system dialog this process does not show could release), `"region_unconfigured"`, or `"credentials_unconfigured"` (a platform-managed provider such as Bedrock whose region or credential source does not resolve without the network; `available` is then false) |
| `harness.llm.available_providers()` | — | list | List providers usable in the current environment (auth configured or no auth required) |
| `harness.llm.known_models()` | — | list | List configured model alias names |
| `harness.llm.qc_default_model(provider)` | provider: string | string/nil | Return the configured cheap QC/repair model for a provider, honoring `BURIN_QC_MODEL` |
| `harness.llm.provider_catalog()` | — | dict | Return the loaded provider/model catalog: providers, aliases, model metadata, normalized family/lineage, pricing, QC defaults, and availability |
| `harness.llm.equivalent_models(selector)` | selector: string | list | Return capability-compatible provider/model routes in the same logical-model equivalence group, excluding the source route |
| `harness.llm.catalog()` | — | list | Return the full configured model catalog as a list of dicts: `[{id, name, provider, context_window, runtime_context_window, capabilities, quality_tags, pricing, availability, deprecated, deprecation_note, ...}, ...]`. Read-only view used by `harn models list` / `harn models recommend` |
| `harness.llm.catalog_refresh(options?)` | `options?: dict\|nil` | dict | Refresh the process-wide provider/model catalog overlay from the configured hosted catalog, validating the remote document before installing it |
| `harness.llm.config(provider?)` | provider: string | dict | Get provider config (base_url, auth_style, etc.) |
| `llm_cost(model, input_tokens, output_tokens)` | model: string, input_tokens: int, output_tokens: int | decimal | Estimate USD cost (exact `decimal`) from catalog pricing, falling back to embedded pricing |
| `harness.llm.session_cost()` | — | dict | Session usage: logical `call_count`, physical `provider_call_count`, tokens, nullable measured `total_cost` and `cost_usd`, `known_cost_usd`, `unpriced_calls`, `usage_unknown_calls`; `budget_charged_usd` separately reports the admission charge, including uncertain reservations |
| `harness.llm.budget(max_cost)` | max_cost: float | nil | Set session budget in USD. LLM calls pre-flight and throw if projected cost would exceed it |
| `harness.llm.budget_remaining()` | — | float or nil | Remaining budget (nil if no budget set) |
| `tiktoken_count_tokens(text, model)` | text: string, model: string | int | Count text with the selected tiktoken encoder for known OpenAI models and labeled Claude/Gemini approximations |
| `tiktoken_tokenizer_info(model)` | model: string | dict | Return `{model, model_family, source, exact, known_model_family, encoder}` for the encoder or heuristic fallback used by a model ID |
| `harness.llm.mock_enqueue(config)` | config: dict | nil | Queue one legacy v0 mock response. Supports `text`, `tool_calls`, `blocks`, `logprobs`, `match` (glob), `consume_match` (consume a matched pattern instead of reusing it), `input_tokens`, `output_tokens`, `thinking`, `stop_reason`, `provider`, `model`, `error: {category, message?, retry_after_ms?}` or provider envelopes `error: {status, kind, reason?, message?, retry_after_ms?}`. v0 entries always use the shared default scope. |
| `harness.llm.mock_snapshot()` | — | dict | Return the pure queue snapshot `{schema, schema_version, strict_scopes, queue_remaining, warnings}` for turn-end checkpoints. |
| `harness.llm.mock_calls()` | — | list | Return calls made to the mock provider, including each call's `mock_scope`, messages, system, and tools |
| `harness.llm.mock_clear()` | — | nil | Clear all queued mock responses and recorded calls |

FIFO mocks (no `match` field) are consumed in order. Pattern-matched mocks
(with `match`) are checked in declaration order against the request transcript
text using glob patterns. They persist by default; add `consume_match: true`
to advance through matching fixtures step by step. When no mocks match, the
default deterministic mock behavior is used.

See [Trigger stdlib](stdlib/triggers.md) for the typed `std/triggers` aliases,
DLQ entry shapes, and the current shallow-path replay / manual-fire caveats.

## Human in the loop

See [Human in the loop](hitl.md) for the full primitive catalog,
event-log topics, bridge contract, and replay semantics.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.interaction.ask_user(prompt, options?)` | prompt: string, options: `{schema?: Schema<T>, timeout?: duration, default?: T}` | `T` | Pause the current dispatch until the host supplies a response. Validates against `schema` when present, otherwise coerces toward `default` when possible. Defaults to a 24-hour timeout; on timeout, returns `default` or throws `HumanTimeoutError` |
| `harness.interaction.request_approval(action, options?)` | action: string, options: `{detail?: any, args?: any, quorum?: int, reviewers?: list<string>, deadline?: duration, principal?: string, evidence_refs?: list<dict>, undo_metadata?: dict, capabilities_requested?: list<string>}` | `{approved, reviewers, approved_at, reason, signatures}` | Emit a durable approval request, wait for quorum, and return the approval record with signed reviewer timestamp receipts. Defaults to quorum 1 and a 24-hour deadline. Denial throws `ApprovalDeniedError` |
| `harness.interaction.dual_control(n, m, action, approvers?)` | `n: int, m: int, action: fn() -> T, approvers: list<string> or nil` | `T` | n-of-m approval gate for executing `action`. Commonly used for destructive or privileged operations. Denial throws `ApprovalDeniedError` |
| `harness.interaction.escalate_to(role, reason)` | role: string, reason: string | `{request_id, role, reason, trace_id, status, accepted_at, reviewer}` | Raise the current dispatch to a higher-trust role and wait for host acceptance. The host or operator resolves it with `harn.hitl.respond` / `harn orchestrator resume` |
| `harness.interaction.hitl_pending(filters?)` | filters: `{since?: string, until?: string, kinds?: list<string>, agent?: string, limit?: int}` or `nil` | `list<{request_id, request_kind, agent, prompt, trace_id, timestamp, approvers, metadata}>` | Read the active event log's pending HITL requests as typed rows, newest first. Returns `[]` when no event log is attached. |

```harn
// Queue specific responses for the mock provider
harness.llm.mock_enqueue({text: "The answer is 42."})
harness.llm.mock_enqueue({
  text: "Let me check that.",
  tool_calls: [{name: "read_file", arguments: {path: "main.rs"}}],
})
const r = harness.llm.call("question", nil, {provider: "mock"})
assert_eq(r.text, "The answer is 42.")

// Pattern-matched mocks (reusable, not consumed)
harness.llm.mock_enqueue({text: "Hello!", match: "*greeting*"})
harness.llm.mock_enqueue({
  text: "step 1", match: "*planner*", consume_match: true,
})
harness.llm.mock_enqueue({
  text: "step 2", match: "*planner*", consume_match: true,
})

// Error injection for testing resilient code paths. The mock
// surfaces as a real `VmError::CategorizedError`, so `error_category`,
// `try { ... } catch`, `harness.llm.call_safe`, and
// `std/llm/caller::llm_caller` all see it the same way they would a live
// provider failure.
harness.llm.mock_enqueue({
  error: {category: "rate_limit", message: "429 Too Many Requests"}
})
harness.llm.mock_enqueue({
  error: {
    status: 503, kind: "transient", reason: "upstream_unavailable",
  }
})

// Scope larger fixtures with
// std/testing::with_llm_script so installation and
// cleanup stay attached to this HarnessLlm instead of process state.
const snapshot = harness.llm.mock_snapshot()

// Inspect what was sent
const calls = harness.llm.mock_calls()
harness.llm.mock_clear()
```

### Transcript helpers

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `transcript(metadata?)` | metadata: dict | transcript | Create a new transcript |
| `transcript_from_messages(messages_or_transcript)` | list or dict | transcript | Normalize a message list into a transcript |
| `transcript_messages(transcript)` | transcript: dict | list | Get transcript messages |
| `transcript_summary(transcript)` | transcript: dict | string or nil | Get transcript summary |
| `transcript_id(transcript)` | transcript: dict | string | Get transcript id |
| `transcript_export(transcript)` | transcript: dict | string | Export transcript as JSON |
| `transcript_import(json_text)` | json_text: string | dict | Import transcript JSON |
| `transcript_fork(transcript, options?)` | transcript: dict, options: dict | transcript | Fork transcript, optionally dropping messages or summary |
| `transcript.inject_reminder(transcript, options)` | transcript: dict, options: dict | dict | Return `{transcript, reminder_id, deduped_count}` after appending a pending `system_reminder` event. `body` is required; `tags`, `dedupe_key`, `ttl_turns`, `preserve_on_compact`, `propagate`, and `role_hint` are optional and validated. A matching `dedupe_key` replaces older pending reminders and emits a lifecycle event when EventLog is active. |
| `transcript.clear_reminders(transcript, selector)` | transcript: dict, selector: dict | dict | Return `{transcript, removed_count}` after removing pending reminders selected by `id`, `tag`, or `dedupe_key`; multiple selectors are combined with AND semantics. |
| `harness.agent.compact_transcript(transcript, options?)` | transcript: dict, options: dict | transcript | Compact a transcript with the runtime compaction engine, preserving durable artifacts and compaction events. Pending reminders are TTL-processed and deduped before compaction; only `preserve_on_compact: true` reminders survive verbatim. `strategy: "custom"` requires `custom_compactor`, a closure called with `(messages, reminders)` that returns the replacement transcript state |
| `harness.agent.transcript_auto_compact(messages, options?)` | messages: list, options: dict | dict | Apply the agent-loop compaction pipeline to a message list using `llm`, `truncate`, or `custom` strategy; returns `{ messages, archived, summary }` |

### Provider configuration

LLM provider endpoints, model aliases, inference rules, and default parameters
are configured via a TOML file. The VM searches for config in this order:

1. Built-in defaults for every cataloged provider, from hosted APIs (Anthropic, OpenAI,
   Gemini, Bedrock, Azure OpenAI, Vertex) to local servers (Ollama,
   llama.cpp, MLX, vLLM, TGI). See the
   [provider capability matrix](./provider-matrix.md).
2. `HARN_HOST_PROVIDERS_CONFIG` when supplied by an embedding host
3. `HARN_PROVIDERS_CONFIG` if set, otherwise `~/.config/harn/providers.toml`
4. The nearest project `harn.toml` `[llm]` table

The files in steps 2-4 are overlays on the built-in defaults. The `[llm]`
section uses the same schema as `providers.toml`, so project and package
manifest can configure provider adapters declaratively:

```toml
[llm.providers.anthropic]
base_url = "https://api.anthropic.com/v1"
auth_style = "header"
auth_header = "x-api-key"
auth_env = "ANTHROPIC_API_KEY"
chat_endpoint = "/messages"

[llm.providers.local]
base_url = "http://localhost:8000"
base_url_env = "LOCAL_LLM_BASE_URL"
auth_style = "none"
chat_endpoint = "/v1/chat/completions"
completion_endpoint = "/v1/completions"

[llm.providers.llamacpp]
base_url = "http://127.0.0.1:8001"
base_url_env = "LLAMACPP_BASE_URL"
auth_style = "none"
chat_endpoint = "/v1/chat/completions"
completion_endpoint = "/v1/completions"

[llm.aliases]
sonnet = { id = "claude-sonnet-5", provider = "anthropic" }

[[llm.inference_rules]]
pattern = "claude-*"
provider = "anthropic"

[[llm.tier_rules]]
pattern = "claude-*"
tier = "frontier"

[llm.model_defaults."qwen/*"]
temperature = 0.3

[llm.model_roles.merge]
provider = "ollama"
model = "devstral-small-2"
temperature = 0.0
```

## Timers

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.timer_start(name?)` | name: string | dict | Start a named timer |
| `harness.runtime.timer_end(timer)` | timer: dict | int | Stop timer, prints elapsed, returns milliseconds |
| `harness.clock.elapsed()` | — | int | Milliseconds since process start |

## Circuit breakers

Protect against cascading failures by tracking error counts and opening
a circuit when a threshold is reached.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.circuit_breaker(name, threshold?, reset_ms?)` | name: string, threshold: int (default 5), reset_ms: int (default 30000) | string | Create a named circuit breaker. Returns the name |
| `harness.runtime.circuit_check(name)` | name: string | string | Check state: `"closed"`, `"open"`, or `"half_open"` (after reset period) |
| `harness.runtime.circuit_record_failure(name)` | name: string | bool | Record a failure. Returns true if the circuit just opened |
| `harness.runtime.circuit_record_success(name)` | name: string | nil | Record a success, resetting failure count and closing the circuit |
| `harness.runtime.circuit_reset(name)` | name: string | nil | Manually reset the circuit to closed |

Example:

```harn
circuit_breaker("api", 3, 10000)

for i in 0..5 {
  if circuit_check("api") == "open" {
    harness.stdio.log("circuit open, skipping call")
  } else {
    try {
      const resp = harness.net.get("https://api.example.com/data")
      circuit_record_success("api")
    } catch e {
      circuit_record_failure("api")
    }
  }
}
```

## Runtime context

Logical task, workflow, trigger, agent-session, and trace introspection.
Use this instead of raw OS thread identity.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `runtime_context()` | none | dict | Return the current logical runtime context with task, workflow, trigger, agent, trace, cancellation, debug, and task-local value fields |
| `task_current()` | none | dict | Alias for `runtime_context()` |
| `runtime_context_values()` | none | dict | Return task-local context values for the current logical task |
| `runtime_context_get(key, default?)` | key: string, default: any | any | Return a task-local value, the provided default, or `nil` |
| `runtime_context_set(key, value)` | key: string, value: any | any | Set a task-local value and return the previous value or `nil` |
| `runtime_context_clear(key)` | key: string | any | Clear a task-local value and return the previous value or `nil` |

Children created by `spawn`, `parallel`, `parallel each`, and
`parallel settle` inherit a snapshot of task-local values. Child writes do not
mutate the parent context.

## Tracing

Distributed tracing primitives for instrumenting pipeline execution.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.obs.trace_start(name)` | name: string | dict | Start a trace span. Returns a span dict with `trace_id`, `span_id`, `name`, `start_ms` |
| `harness.obs.trace_end(span)` | span: dict | nil | End a span and emit a structured log line with duration |
| `harness.obs.trace_id()` | none | string or nil | Current trace ID from the span stack, or nil if no active span |
| `harness.obs.enable_tracing(enabled?)` | enabled: bool (default true) | nil | Enable or disable pipeline-level tracing |
| `harness.obs.trace_spans()` | none | list | Peek at recorded trace spans |
| `harness.obs.trace_summary()` | none | string | Formatted summary of trace spans |

Example:

```harn
const span = trace_start("fetch_data")
// ... do work ...
trace_end(span)

harness.stdio.log(trace_summary())
```

### Agent trace events

Fine-grained agent loop trace events for observability and debugging.
Events are collected during `agent_loop` execution and can be inspected
after the loop completes.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.obs.agent_trace()` | none | list | Peek at collected agent trace events. Each event is a dict with a `type` field (`llm_call`, `tool_execution`, `tool_rejected`, `loop_intervention`, `context_compaction`, `phase_change`, `loop_complete`) and type-specific fields |
| `harness.obs.agent_trace_summary()` | none | dict | Rolled-up summary of agent trace events with aggregated token counts, durations, tool usage, and iteration counts |

Example:

```harn,ignore
const result = agent_loop(
  harness, "summarize this file", nil, {tools: [read_file]},
)
const summary = agent_trace_summary()
harness.stdio.log("LLM calls: " + str(summary.llm_calls))
harness.stdio.log("Tools used: " + str(summary.tools_used))
```

## Error classification

Structured error throwing and classification for retry logic and error handling.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `throw_error(message, category?)` | message: string, category: string | never | Throw a categorized error. The error is a dict with `message` and `category` fields |
| `error_category(err)` | err: any | string | Extract category from a caught error. Returns one of the [error categories](#error-categories) |
| `is_timeout(err)` | err: any | bool | Check if error is a timeout |
| `is_rate_limited(err)` | err: any | bool | Check if error is a rate limit |

### Error categories

Every categorized error carries one of these strings. This table is the
canonical list — `error_category()`, `harness.llm.call_safe()`'s `error.category`, and
`throw_error()`'s `category` argument all draw from it. Code that switches on a
category should keep a default branch: the set grows as the runtime learns to
distinguish new failure modes.

| Category | Meaning |
|---|---|
| `timeout` | Network or connection timeout |
| `auth` | Authentication or authorization failure |
| `invalid_request` | A provider rejected the request. Correct the request before trying again |
| `rate_limit` | Rate limit exceeded (HTTP 429 / quota) |
| `overloaded` | Upstream provider is shedding load (HTTP 503 / 529). Distinct from `rate_limit`: no quota was exceeded and the provider recovers on its own |
| `server_error` | Provider-side 5xx (500, 502) that is not specifically overload |
| `transient_network` | Network-level transient failure — connection reset, DNS hiccup, partial stream. Retryable but not provider-status-coded |
| `resource_busy` | A shared local resource is temporarily unavailable, such as a contended database write lock |
| `schema_incompatible` | A persistent store uses a newer unsupported schema. Retrying cannot help; upgrade the runtime or deliberately degrade |
| `schema_validation` | LLM output failed schema validation. Retryable via `schema_retries` |
| `schema_stream_aborted` | A streaming response was aborted because the partial content could not satisfy the `output` schema. Consumes one `schema_retries` slot; configure with `output.stream_abort` |
| `tool_error` | Tool execution failed |
| `tool_rejected` | The host refused the tool — not permitted, or not in the allowlist |
| `egress_blocked` | Outbound network egress was blocked by policy |
| `cancelled` | The operation was cancelled |
| `channel_closed` | A channel closed before the operation could complete |
| `not_found` | Resource not found |
| `circuit_open` | The circuit breaker is open |
| `budget_exceeded` | An LLM cost or token budget would be exceeded |
| `internal` | An engine or wiring bug — an undefined builtin, corrupt bytecode, a violated VM invariant. Retrying and rewording the prompt cannot fix it, so the agent loop re-raises rather than folding it into a tool observation |
| `environment` | A host environment or infrastructure gap, not the workload's code — a developer-toolchain root or cache outside the sandbox profile, a missing system binary, or another provisioning problem. The fix is to widen the sandbox/config or provision the host; embedders branch on this to avoid blaming the model for an environment gap |
| `generic` | Unclassified |

Example:

```harn
try {
  throw_error("request timed out", "timeout")
} catch e {
  if is_timeout(e) {
    harness.stdio.log("will retry after backoff")
  }
  harness.stdio.log(error_category(e))  // "timeout"
}
```

## Tool registry (low-level)

Low-level tool management functions for building and inspecting tool
registries programmatically. For MCP serving, see the `tool_define` /
`mcp_tools` API above.

For declarative batches, `import { ToolRegistry, ToolDefinitionSpec,
tool_define_many, tool_registry_from } from "std/tools"`.
`tool_define_many(registry, specs: list<ToolDefinitionSpec>)` adds typed
`{name, description, parameters, handler, ...}` specs to a `ToolRegistry`, and
`tool_registry_from(specs, options?)` creates a fresh registry from the same
shape. `options` is the closed `{info?, components?, cli?}` record.
`components` uses the same `{schemas: {...}}` envelope as the portable catalog,
so reusable schemas remain attached through selection and adapter projection.
Packages that forward registries should name `ToolRegistry` on public
boundaries instead of `dict` or a local structural copy.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.tools.remove(registry, name)` | registry: `ToolRegistry`, name: string | `ToolRegistry` | Remove a tool by name |
| `tool_list(registry)` | registry: `ToolRegistry` | list | List tools as `[{name, description, parameters}]` |
| `tool_find(registry, name)` | registry: `ToolRegistry`, name: string | dict or nil | Find a tool entry by name |
| `tool_select(registry, names)` | registry: `ToolRegistry`, names: list | `ToolRegistry` | Return a registry containing only the named tools |
| `tool_count(registry)` | registry: `ToolRegistry` | int | Number of tools in the registry |
| `tool_describe(registry)` | registry: `ToolRegistry` | string | Human-readable summary of all tools |
| `tool_schema(registry)` | registry: `ToolRegistry` | `ToolCatalog` | Project the registry, including its reusable component schemas, into `harn-tools/2.0` |
| `tool_registry_validate(registry)` | registry: `ToolRegistry` | `ToolRegistry` | Validate schemas and CLI metadata through the execution contract, then return the same registry without invoking handlers |
| `tool_prompt(registry)` | registry: `ToolRegistry` | string | Generate an LLM system prompt describing available tools |
| `tool_parse_call(text)` | text: string | list | Parse `<tool_call>...</tool_call>` XML from LLM output |
| `tool_format_result(name, result)` | name, result: string | string | Format a `<tool_result>` XML envelope |

`composition_binding_manifest(tool_list(registry))` projects a registry into a
prompt-visible Code Mode API. The default manifest hides denied tools; pass
`{include_denied: true}` only when producing audit/debug examples.

## Structured logging

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.obs.log(message, level?, fields?)` | message: string, optional level and fields | any | Emit a structured log event |
| `harness.obs.log_debug(message, fields?)` | message: any, optional fields | nil | Emit a debug log line |
| `harness.obs.log_info(message, fields?)` | message: any, optional fields | nil | Emit an info log line |
| `harness.obs.log_warn(message, fields?)` | message: any, optional fields | nil | Emit a warning log line |
| `harness.obs.log_error(message, fields?)` | message: any, optional fields | nil | Emit an error log line |
| `harness.obs.set_level(level)` | level: `debug`, `info`, `warn`, or `error` | nil | Set the minimum structured log level |
| `harness.obs.log_json(key, value)` | key: string, value: any | nil | Emit a JSON log line with timestamp |

## Metadata

Project metadata store backed by host-managed sharded JSON files.
Supports hierarchical namespace resolution (child directories inherit
from parents). The default filesystem backend persists namespace shards
under `.harn/metadata/<namespace>/entries.json` and still reads the legacy
monolithic `root.json` shard.

The `HarnessProject` adapter uses this same store when no attached host bridge
handles an operation. CLI, debugger, and conformance runs therefore share the
project metadata path used by hosted runs while still giving an attached
product host precedence for product-owned metadata.

Directory entries inherit; file entries do not. The shard schema is shared:
each namespace shard has a directory map under `entries` and an optional
file map under `files`, both keyed by normalized relative path. Shards
without a `files` section load unchanged.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.project.metadata_get(request)` | request: `{dir, namespace?}` | dict \| nil | Read metadata with inheritance |
| `harness.project.metadata_inspect(request)` | request: `{dir, namespace?}` | dict \| nil | Read resolved metadata while preserving namespaces |
| `harness.project.metadata_entries(request?)` | request: `{namespace?}` | list | List stored directories with local and resolved metadata |
| `harness.project.metadata_set(request)` | request: `{dir, namespace, value}` | nil | Write metadata for directory/namespace |
| `harness.project.metadata_save(request)` | request: dict | nil | Flush metadata to disk |
| `harness.project.metadata_stale(request?)` | request: `{project?}` | dict | Check staleness: `{any_stale, tier1, tier2}` |
| `harness.project.metadata_status(request?)` | request: `{namespace?}` | dict | Summarize directory counts, namespaces, missing hashes, and stale state |
| `harness.project.metadata_refresh_hashes(request)` | request: dict | nil | Refresh structure hashes for live directories. Removed directories retain their previous hashes and stay stale. Other read failures leave all previous hashes intact and raise an error. |
| `harness.project.content_hash(dir)` | dir: string | string | Fingerprint immediate entry names, types, sizes, and modification times, including available subsecond precision. Raises an error if a directory or entry cannot be read. |
| `harness.project.path_metadata_get(request)` | request: `{path, namespace?, kind?}` | dict \| nil | Read metadata at an exact path. File entries (default) do not inherit; `kind: "dir"` falls back to hierarchical resolution. |
| `harness.project.path_metadata_set(request)` | request: `{path, namespace, value, kind?}` | nil | Write metadata durably at an exact path before returning. Defaults to `kind: "file"`. |
| `harness.project.path_metadata_entries(request?)` | request: `{namespace?, kind?}` | list | List stored entries keyed by normalized relative path. Defaults to files only. |
| `harness.project.scan_directory(path?, options?)` | path: string, options: dict | list | Enumerate files and directories with optional `pattern`, `max_depth`, `include_hidden`, `include_dirs`, and `include_files` |

Directory fingerprints detect metadata staleness; they do not hash file bytes or
recurse into subdirectories. Fingerprint encodings can change between runtime
versions. A stored fingerprint from an older encoding becomes stale and must be
refreshed. Staleness checks treat unreadable directories as stale.

## Verification profiles

A verification profile record set is a versioned (`schemaVersion: 1`) list of
check rows keyed by scope selectors (`scope.repo` exact, `scope.dir` glob,
`scope.language` case-insensitive, `scope.task` exact), resolved
most-specific-wins with task > language > dir glob > repo. Rows carry the
check command template, timing percentiles, the last run's outcome with its
file→hash snapshot binding, toolchain identity, trust level, and resource
class — all as data; no language or toolchain is hardcoded. Unknown fields
round-trip untouched. The set persists through the project metadata store
under the `verification-profiles` namespace.

The stale-diagnostic contract classifies a diagnostic envelope
`{rung, rowId?, at, snapshot}` against current file hashes: `bound_fresh`
(may feed no-progress detectors, escalation streaks, verifier signatures,
and completion gates), `bound_stale` (an edit superseded the snapshot;
advisory only), or `unbound` (no binding; advisory only).

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.runtime.verification_profiles_get(dir?)` | dir: string | dict \| nil | Read the record set with hierarchical directory resolution |
| `harness.runtime.verification_profiles_set(record_set, dir?)` | record_set: dict, dir: string | nil | Replace and persist the record set; validates `schemaVersion`/`rows`, preserves unknown fields |
| `harness.runtime.verification_profile_resolve(query, dir?)` | query: `{repo?, path?, language?, task?}`, dir: string | dict \| nil | Most-specific matching row, or nil when none applies |
| `harness.runtime.verification_profile_matches(query, dir?)` | query: `{repo?, path?, language?, task?}`, dir: string | list | All matching profile rows as `{row, specificity, index}`, ordered by selector specificity and stable row order |
| `harness.runtime.verification_profile_record_run(row_id, observation, dir?)` | row_id: string, observation: `{durationMs?, warm?, at?, exit?, failureSignature?, snapshot?}`, dir: string | dict \| nil | Fold one run into a row's timing percentiles and `lastRun`, persist, return the updated row |
| `verification_diagnostic_classify(envelope, current_hashes)` | envelope: dict \| nil, current_hashes: dict | dict | Classify the envelope: `{status, staleFiles, feedsGates, advisory, reason, rung?, rowId?}` |

## Project introspection

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.project.fingerprint(path?)` | path: string | `ProjectFingerprint` | Return a normalized shallow project profile for the current working directory or the supplied path |
| `harness.project.context_profile(path?, options?)` | path: string, options: `{signals?: dict, fingerprint?: dict, remote?: string \| dict, credentials?: list \| dict, include_env_credentials?: bool}` | `ProjectContextProfile` | Resolve project signals into active profile IDs, prompt fragments, skills, tool groups, MCP preset candidates, caps, redacted signal provenance, and token-delta metadata |

`ProjectFingerprint` has these fields:

- `primary_language`: `"rust"`, `"typescript"`, `"python"`, `"go"`, `"swift"`, `"ruby"`, `"mixed"`, or `"unknown"`
- `languages`: all detected top-level languages in stable order
- `frameworks`: shallow framework signals such as `"axum"`, `"next"`, `"react"`, `"django"`, `"fastapi"`, or `"rails"`
- `package_manager`: the dominant normalized package manager tag such as
  `"cargo"`, `"spm"`, `"pnpm"`, `"npm"`, `"uv"`, `"poetry"`, `"pip"`,
  `"go-mod"`, or `"bundler"`
- `package_managers`: detected package managers such as `"cargo"`, `"npm"`,
  `"pnpm"`, `"yarn"`, `"uv"`, `"poetry"`, `"pip"`, `"go-mod"`, or `"bundler"`
- `test_runner`: the dominant normalized test runner tag such as `"nextest"`,
  `"cargo-test"`, `"vitest"`, `"pytest"`, `"go-test"`, or `"xctest"`
- `build_tool`: the dominant normalized build tool tag such as `"cargo"`,
  `"spm"`, `"next"`, `"vite"`, `"uv"`, `"poetry"`, or `"go"`
- `vcs`: `"git"`, `"hg"`, or `nil` when no VCS root is detected
- `ci`: detected CI providers such as `"github-actions"`, `"gitlab-ci"`,
  `"circleci"`, `"buildkite"`, `"azure-pipelines"`, or `"bitrise"`
- `has_tests`: `true` when a standard test directory such as `tests/`, `test/`, `__tests__/`, or `spec/` is present
- `has_ci`: `true` when CI config such as `.github/workflows/` or `.gitlab-ci.yml` is present
- `lockfile_paths`: relative paths to detected lockfiles such as `Cargo.lock`,
  `package-lock.json`, `pnpm-lock.yaml`, `uv.lock`, `go.sum`, or `Package.resolved`

`ProjectContextProfile` has these top-level fields:

- `profile_ids`: active profile IDs such as `"git"`, `"github"`, `"rust"`, `"node"`, `"python"`, and `"swift"`
- `prompt_fragments`: fragments accepted by the prompt reducer and gated by `requires_caps`
- `skills`, `tool_groups`, `mcp_presets`, and `mcp_preset_candidates`:
  candidate bindings for existing skill/tool/preset surfaces. Project detection
  does not activate a full skill body by itself; Harn requires matching task
  intent, an explicit `load_skill`, or a served tool whose typed namespace
  intersects one of the profile's `tool_groups`.
- `caps`: capability flags that explain profile-fragment inclusion in `prompt_explain(...)`
- `signals`: normalized project fingerprint, redacted Git remote, signal source, and credential aliases
- `token_delta`: estimated tokens/bytes for activated profile fragments versus the always-on profile catalog

## Secret scanning

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `secret_scan(content, hashes?)` | content: string, hashes: `list<string>` | list of typed findings | Scan for leaked credentials, or use a supplied SHA-256 token denylist |
| `secret_pattern_catalog()` | none | list of records | Read the compiled catalog in detector order, with `redaction_name`, `detector`, `source`, `title`, `regex`, and `precision` string fields |
| `self_review(diff, rubric?, max_rounds?)` | diff: string, rubric: string, max_rounds: int | dict | Run a structured pre-PR self-review over a diff, merge in `secret_scan` blockers, and append a `pr.self_review` trust-graph record with review metadata |

With a `hashes` list, `secret_scan` checks only tokens matching
`[A-Za-z0-9._-]+`. It lowercases each token before hashing, so a hostname and
its longer domain form are distinct tokens. Each hash must be a lowercase,
64-character SHA-256 digest. Empty or invalid lists fail rather than report a
clean scan. Omit `hashes`, or pass `nil`, to use the credential-pattern scan.

Hash findings contain `detector`, `source`, `title`, `precision`, `line`,
`column_start`, `column_end`, `start_offset`, `end_offset`, `redacted`, and
`fingerprint`. Lines and character columns start at 1; byte offsets start at 0
and end just after the match. `redacted` is always `[hash match]`, and
`fingerprint` is the complete lowercase digest. No part of a matched token is
returned. The same implementation runs in native and portable programs.

Use `precision == "high"` for self-identifying token patterns that a host can
compile with its own regex engine. Heuristic patterns need context checks beyond
their regex; use `secret_scan` to classify text. The catalog contains public
pattern definitions, not credential values, and is available in native and
portable execution without file or network access.

`self_review(...)` uses the existing tier-based model resolver with
`model_tier: "small"` today, so it benefits from Harn's current
provider/model fallback chain without waiting on the broader routing DSL work.

The builtin accepts either a custom rubric string or one of the built-in preset
names:

- `default` — correctness, test coverage, security, and style
- `code` — correctness, regressions, tests, and API compatibility
- `docs` — accuracy, implementation drift, examples, and migration notes
- `infra` — rollout safety, observability, failure modes, and rollback posture
- `security` — credential exposure, auth, data handling, and hardening gaps

It returns a structured result with:

- `summary`
- `findings`
- `has_blocking_findings`
- `rounds`
- `secret_scan_findings`
- `trust_record`

## MCP (Model Context Protocol)

Connect to external tool servers using the
[Model Context Protocol](https://modelcontextprotocol.io). Harn supports
stdio transport (spawns a child process) and HTTP transport for remote
MCP servers.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.tools.mcp_roots()` / `harn.mcp.roots()` | none | list | Return the MCP roots Harn exposes to connected servers (`uri`, `name`, `path`) |
| `harness.tools.mcp_client_roots()` / `harn.mcp.client_roots()` | none | list | From a Harn-served MCP handler, resolve client roots through a stable `input_required` round |
| `harness.tools.mcp_connect(command, args?, options?)` | command: string, args: list, options: dict | mcp\_client | Spawn an MCP server; the official SDK negotiates the protocol and owns older stdio compatibility |
| `harness.tools.mcp_list_tools(client)` | client: mcp\_client | list | List available tools from the server |
| `harness.tools.mcp_call(client, name, arguments?)` | client: mcp\_client, name: string, arguments: dict | string or list | Call a tool and return the result |
| `harness.tools.mcp_list_resources(client)` | client: mcp\_client | list | List available resources from the server |
| `harness.tools.mcp_list_resource_templates(client)` | client: mcp\_client | list | List resource templates (URI templates) from the server |
| `harness.tools.mcp_read_resource(client, uri)` | client: mcp\_client, uri: string | string or list | Read a resource by URI |
| `harness.tools.mcp_list_prompts(client)` | client: mcp\_client | list | List available prompts from the server |
| `harness.tools.mcp_get_prompt(client, name, arguments?)` | client: mcp\_client, name: string, arguments: dict | dict | Get a prompt with optional arguments |
| `harness.tools.mcp_server_info(client)` | client: mcp\_client | dict | Get connection info (`name`, `connected`) plus the negotiated server `discovery` record and advisory `instructions` when supplied |
| `harness.tools.mcp_disconnect(client)` | client: mcp\_client | nil | Kill the server process and release resources |

Example:

```harn
const client = harness.tools.mcp_connect(
  "npx",
  ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
)
const tools = harness.tools.mcp_list_tools(client)
harness.stdio.log(tools)

const result = harness.tools.mcp_call(
  client, "read_file", {"path": "/tmp/hello.txt"},
)
harness.stdio.log(result)

harness.tools.mcp_disconnect(client)
```

Notes:

- `mcp_call` returns a string when the tool produces a single text block,
  a list of content dicts for multi-block results, or nil when empty.
- Harn requests stable MCP `2026-07-28`. The official SDK owns stdio discovery,
  framing, negotiation, and older initialize-era compatibility. Harn does not
  maintain a second negotiation or legacy-mode implementation.
- HTTP clients use stable stateless request/response transport with per-request
  metadata. Harn does not emulate the older session lifecycle for HTTP peers.
- In stable HTTP mode Harn sends `MCP-Protocol-Version`, `Mcp-Method`, and
  `Mcp-Name` where required, does not require `MCP-Session-Id`, mirrors
  `x-mcp-header` tool-schema annotations into `Mcp-Param-*` headers for
  `tools/call`, and handles `input_required` tool results by resolving roots,
  elicitation, and sampling requests before retrying the call.
- Harn advertises the stable tasks extension. `mcp_call` polls `tasks/get`,
  submits outstanding MRTR input through `tasks/update`, and returns the
  completed tool result. The synchronous call has the same 60-second bound as
  a non-task MCP request.
- If the tool reports `isError: true`, `mcp_call` throws the error text.
- `mcp_connect` throws if the command cannot be spawned or SDK negotiation or
  stable discovery fails.

### Auto-connecting MCP servers via harn.toml

Instead of calling `mcp_connect` manually, you can declare MCP servers in
`harn.toml`. They will be connected automatically before the pipeline executes
and made available through the global `mcp` dict.

Add a `[[mcp]]` entry for each server:

```toml
[[mcp]]
name = "filesystem"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]

[[mcp]]
name = "github"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
```

Each entry requires:

| Field | Type | Description |
|---|---|---|
| `name` | string | Identifier used to access the client (e.g., `mcp.filesystem`) |
| `command` | string | Executable to spawn for stdio transports |
| `args` | list of strings | Command-line arguments for stdio transports (default: empty) |
| `transport` | string | `stdio` (default) or `http` |
| `url` | string | Remote MCP server URL for HTTP transports |
| `auth_token` | string | Optional explicit bearer token for HTTP transports |
| `token_exchange` | dict | Optional RFC 8693 token-exchange opt-in for HTTP transports |
| `client_id` | string | Optional pre-registered OAuth client ID for HTTP transports |
| `client_secret` | string | Optional pre-registered OAuth client secret |
| `scopes` | string | Optional OAuth scope string for login/consent |
| `protocol_version` | string | Optional MCP protocol version override |

`token_exchange` is off when omitted. When present, Harn exchanges the base
bearer for a transient delegated bearer while a session actor chain is active,
then sends the delegated token on the MCP HTTP request. The token is not stored
as the base credential. Common keys are `token_url`, required `actor_token`,
`actor_token_type` (`jwt` by default), `subject_token_type` (`access_token` by
default), `requested_token_type`, `scope`, `resource`, `audience`, and optional
client-auth fields `client_id`, `client_secret`, and
`token_endpoint_auth_method`.

The connected clients are available as properties on the `mcp` global dict:

```harn
pipeline default(harness: Harness) {
  const tools = harness.tools.mcp_list_tools(mcp.filesystem)
  harness.stdio.log(tools)

  const result = harness.tools.mcp_call(
    mcp.github, "list_issues", {repo: "harn"},
  )
  harness.stdio.log(result)
}
```

If a server fails to connect, a warning is printed to stderr and that
server is omitted from the `mcp` dict. Other servers still connect
normally. The `mcp` global is only defined when at least one server
connects successfully.

For HTTP MCP servers, use the CLI to establish OAuth once and let Harn
reuse the stored token automatically:

```bash
harn mcp redirect-uri
harn mcp login linear
```

### MCP server mode

Harn pipelines can expose tools, resources, resource templates, and prompts
as an MCP server using `harn serve mcp`. The CLI serves them over stdio
or Streamable HTTP using the MCP protocol, making them callable by Claude
Desktop, Cursor, or any MCP client.

**Declarative syntax** (preferred):

```harn
tool greet(name: string) -> string {
  description "Greet someone by name"
  "Hello, " + name + "!"
}
```

The `tool` keyword declares a tool with typed parameters, an optional
description, and a body. Parameter types map to JSON Schema
(`string` -> `"string"`, `int` -> `"integer"`, `float` -> `"number"`,
`bool` -> `"boolean"`). Parameters with default values are emitted as
optional schema fields (`required: false`) and carry their `default`
value into the generated tool registry entry. Each `tool` declaration produces its own
tool registry dict.

**Programmatic API**:

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `tool_registry()` | — | `ToolRegistry` | Create an empty `{_type: "tool_registry", tools: []}` registry (`ToolRegistry` is exported from `std/tools`) |
| `tool_define(registry, name, desc, config)` | registry: `ToolRegistry`, name, desc: string, config: dict | `ToolRegistry` | Add a tool (config: `{parameters, handler, returns?, annotations?, ...}`) |
| `tool_define_many(registry, specs)` | registry: `ToolRegistry`, specs: `list<ToolDefinitionSpec>` | `ToolRegistry` | Stdlib helper from `std/tools`; add many declarative tool specs to a registry |
| `tool_registry_from(specs, options?)` | specs: `list<ToolDefinitionSpec>`, options: `ToolRegistryOptions?` | `ToolRegistry` | Stdlib helper from `std/tools`; create a registry with optional info, reusable schemas, and CLI parent metadata |
| `harness.tools.synthesize(config)` | config: dict | closure | Synthesize a deterministic callable tool from a natural-language description |
| `harness.tools.synthesis_cache()` | — | list | Inspect pinned synthesized tool specs for the current run |
| `harness.tools.synthesis_clear()` | — | nil | Clear the current run's synthesized tool cache |
| `composition_binding_manifest(tools, options?)` | tools: list or dict, options?: dict | dict | Build a stable Code Mode binding manifest; `options.state` may grant bounded session state |
| `harness.tools.composition_execute(snippet, manifest, options?)` | snippet: string, manifest: dict, options?: dict | dict | Execute a read-only Harn composition snippet and return parent/child audit data |
| `composition_search_examples(query?, limit?)` | query?: string, limit?: int | list | Return curated read-only composition examples |
| `composition_harn_api(manifest)` | manifest: dict | string | Emit typed Harn wrapper declarations for a Code Mode binding manifest |
| `composition_typescript_declarations(manifest)` | manifest: dict | string | Emit declaration-only TypeScript bindings from the manifest |
| `composition_crystallization_trace(report, options?)` | report: dict, options?: dict | dict | Convert a composition report into crystallization trace input |
| `harness.tools.mcp_tools(registry)` | registry: dict | nil | Register tools for MCP serving |
| `harness.tools.mcp_resource(config)` | config: dict | nil | Register a static resource (`{uri, name, text, title?, description?, mime_type?, meta?}`) |
| `harness.tools.mcp_resource_template(config)` | config: dict | nil | Register a resource template (`{uri_template, name, handler, title?, description?, mime_type?, completions?}`); `completions` maps declared URI variables to static suggestion lists or completion closures |
| `harness.tools.mcp_prompt(config)` | config: dict | nil | Register a prompt (`{name, handler, title?, description?, arguments?}`); prompt arguments accept `name`, optional `title`, `description`, `required`, and `suggestions`/`completions` or a `complete` closure |
| `harness.tools.mcp_report_progress(progress, opts?)` | progress: number, opts?: dict | bool | Emit a `notifications/progress` update for the in-flight MCP tool call (no-op when the client did not opt in via `_meta.progressToken`). `opts`: `{total?: number, message?: string, token?: string\|number}` |

Resource, template, and prompt declarations reject unknown fields, mistyped string fields,
duplicate resource URIs or prompt names, and malformed arguments or completion
sources. Resource URIs must parse as absolute URIs; resource templates support
simple `{name}` variables and may only offer completions for declared variables.
`harn serve mcp` refuses the whole candidate if a declaration fails, even when
the script catches the individual error. Static resource `text` must be a string.

The `composition_*` builtins back [Governed Code Mode](./code-mode.md). The
executor is read-only: it rejects imports, writes, process execution, network
access, direct HITL, parallel/spawn, and calls outside the manifest bindings and
pure data helpers. Composition snippets may use `map_bounded(...)` for settled
fan-out; child binding calls still honor global and per-MCP-server concurrency
caps, retry policy, trusted MCP annotation gates, idempotency keys, and
`outputSchema` validation. `std/composition` adds MCP-focused helpers including
`composition_mcp_api(...)`, `composition_mcp_execute(...)`, and
`composition_mcp_tools(...)`, which registers the compact MCP profile tools
`harn.code.search_examples`, `harn.code.generate_harn_api`, and
`harn.code.execute_composition`. The MCP executor profile returns only a
reduced result envelope by default; use `harness.tools.composition_execute(...)` directly for
the full child audit report.

`composition_binding_manifest(..., {state: {...}})` injects the
`state.get(key)`, `state.put(key, value)`, `state.list()`, and
`state.delete(key)` bindings. State is disabled by default, accepts only JSON,
and is scoped by the explicit or current agent `session_id` and manifest hash.
Configure `max_value_bytes`, `max_total_bytes`, and `max_keys`; failed
operations return typed errors and remain visible as ordinary composition child
results. State windows are cleared at session end and are never durable. See
[Governed Code Mode](./code-mode.md#session-scoped-state).

`tool_synthesize(config)` is the guarded natural-language tool bootstrapper. It
returns a callable closure and pins the synthesis in an in-memory cache keyed by
a deterministic hash of the normalized description, schemas, capabilities, and
executor. By default the synthesized tool is `executor: "dry_run"`: calling it
validates required arguments and returns a structured preview, but does not hit
external systems.

```harn
const calendar = tool_synthesize({
  description: "fetch the user's calendar for a given date range",
  name: "calendar_fetch",
  parameters: {
    start: {type: "string"},
    end: {type: "string"},
  },
  return_type: {type: "object", properties: {events: {type: "array"}}},
  capabilities: ["http", "oauth:google"],
})

const preview = calendar({start: "2026-04-29", end: "2026-05-06"})
```

To dispatch for real, the synthesis must declare an explicit backend:
`executor: "host_bridge"` with `host_tool`, or `executor: "mcp_server"` with
`mcp_tool` and a connected `mcp_client`. Host and MCP calls still pass through
the active execution policy. `tool_synthesize` does not accept arbitrary
generated Harn handlers; use `tool_define` when the executable body is known and
reviewed.

Tool annotations (MCP spec `annotations` field) can be passed in the
`tool_define` config to describe tool behavior:

```harn
tools = tool_define(tools, "search", "Search files", {
  parameters: { query: {type: "string"} },
  returns: {type: "string"},
  handler: { args -> "results for ${args.query}" },
  annotations: {
    title: "File Search",
    readOnlyHint: true,
    destructiveHint: false
  }
})
```

Unknown `tool_define` config keys are preserved on the tool entry. Workflow
graphs use this to carry runtime policy metadata directly on a tool registry,
for example:

```harn
tools = tool_define(tools, "read", "Read files", {
  parameters: { path: {type: "string"} },
  returns: {type: "string"},
  handler: nil,
  policy: {
    capabilities: {workspace: ["read_text"]},
    side_effect_level: "read_only",
    path_params: ["path"],
    mutation_classification: "read_only"
  }
})
```

When a workflow node uses that registry, Harn intersects the declared tool
policy with the graph, node, and host ceilings during validation and at
execution time.

### Declarative tool approval

`agent_loop`, `workflow_execute`, and workflow stage nodes accept an
`approval_policy` option that declaratively gates tool calls:

```harn
agent_loop(harness, "task", "system", {
  approval_policy: {
    rules: [
      {deny: {path: "**/.env*"}, reason: "credential file"},
      {ask: {tool: "edit_*", path: "src/**"}, reason: "workspace edit"},
      {deny: {tool: "run_command", command: ["*curl*", "*wget*"]}}
    ],
    auto_approve: ["read*", "list_*"],
    auto_deny: ["shell*"],
    require_approval: ["edit_*", "write_*"],
    write_path_allowlist: ["/workspace/**"],
    repeat_limit: 3
  }
})
```

`rules` is the typed policy DSL. Each rule uses `allow`, `ask`, or `deny`
shorthand, or `{action: "ask", match: {...}}`. Match fields are ANDed inside a
rule and accept strings or string lists:

| Field | Matches |
|---|---|
| `tool` | Tool-name glob |
| `tool_kind` | Annotated ACP tool kind (`read`, `edit`, `execute`, `fetch`, ...) |
| `side_effect` | Annotated side-effect level (`read_only`, `workspace_write`, `process_exec`, `network_read`, `network`, `desktop_control`) |
| `path` | Declared path arguments from `ToolAnnotations.arg_schema.path_params` |
| `command` / `command_identity` | Shell text or normalized argv/program identity |
| `url` / `domain` / `method` | URL strings, normalized host domains, and HTTP methods found in tool args |
| `mcp_server` / `mcp_tool` | MCP owner inferred from `<server>__<tool>` names or MCP arg metadata |
| `agent` / `persona` / `mode` | Agent/persona/mode identity from args or trigger context |
| `capability` | Annotated capability operation such as `workspace.read_text` |
| `repeat_count_gte` | Same `(session, tool, args)` call count threshold |

A rule can set `identity_match: "literal"` for a remembered invocation. This
compares all captured string fields, including resource scopes, by exact equality after
the evaluator's normal context normalization, except `command`, which compares
the raw shell text without collapsing quoted whitespace. A shell-text grant
does not match an `argv` invocation or mixed shell/argv input. Normalized
receipt text cannot replace the raw command for a literal grant. A literal `*` in a remembered
command is not a wildcard, and extra shell text does not match. `command`
matches the complete command; `command_identity` matches the executable name.
Literal paths, URLs, domains, side effects, and agent/persona/mode values do not
expand wildcards or URL fragments. The default `identity_match:
"pattern"` retains authored rule behavior. Unknown identity modes are invalid.
Literal identity changes only matching; rule authority, refusal precedence,
sensitive-path guards, and explicit environment-write grants still apply.

Deny beats ask, and ask beats allow regardless of rule order. Legacy
`auto_deny`, `require_approval`, and `auto_approve` are evaluated through the
same precedence model, so old policy bags remain valid while the richer DSL is
available. Tools that match no pattern default to `AutoApproved`.

When an `approval_policy` is active, Harn denies sensitive paths such as `.env`,
private keys, and credential files by default. Paths come from annotated
`arg_schema.path_params`; the direct policy API retains conventional path-field
aliases for unannotated callers. Effective file-reader command operands are
projected by the command policy's quote-aware parser, so a real `cat .env` is
denied while source code that merely mentions it is not. Declared host-absolute
paths outside the workspace are also denied unless `external_roots` explicitly
allows the root or `allow_external_paths: true` is set. Set
`allow_sensitive_paths: true` only when a host already mediates secret reads.

Each `external_roots` entry grants an access mode. Write it as
`{path: "/opt/fixtures", access: "read"}` or
`{path: "/opt/scratch", access: "read_write"}`. `access` defaults to `read`,
and a bare path string also means `read`. Under a `read` root:

- the approval boundary refuses any call that is not known to be read-only
  (side effect `workspace_write` or stronger, or a non-read tool kind) with
  the refusal id `external_root_read_only`, whose reason names the path, the
  root, and its mode. This holds even with `allow_external_paths: true`.

An approval-policy root does not by itself grant filesystem access. The
`harness.fs.*` builtins and confined child processes read only the capability
policy's `read_only_roots`, so a caller-authored approval policy cannot widen
the parent's filesystem ceiling. A host that wants a `read` root readable by
those builtins and children projects it into `read_only_roots` as well.

When roots nest, the deepest root containing a path decides its mode. Each
decision receipt lists the roots that governed its declared paths, with their
modes, under `context.external_roots`.

`ask` and `require_approval` call the host via the canonical ACP
`session/request_permission` request and **fail closed** if the host does not
implement it. The prompt payload includes a `policyDecision` receipt with the
matched rule, risk labels, normalized context, and rationale. Permission grant
and denial transcript events carry the same receipt under
`metadata.policy_decision` for replay and audit.

Example profiles:

```harn
const local_dev_policy = {
  rules: [
    {allow: {tool_kind: ["read", "search"]}},
    {
      ask: {tool_kind: ["edit", "move"], path: "src/**"},
      reason: "workspace mutation",
    },
    {
      deny: {command: ["*curl*", "*wget*"]},
      reason: "downloaded shell is not allowed",
    }
  ],
  repeat_limit: 3
}

const ci_headless_policy = {
  rules: [
    {allow: {tool_kind: ["read", "search"]}},
    {
      allow: {
        tool: "run_command", command_identity: ["cargo", "npm", "make"],
      }
    },
    {deny: "*"}
  ],
  allow_sensitive_paths: false,
  repeat_limit: 1,
  repeat_action: "deny"
}

const managed_enterprise_policy = {
  rules: [
    {
      ask: {side_effect: ["workspace_write", "process_exec", "network"]},
      reason: "managed approval",
    },
    {deny: {domain: ["*.pastebin.com", "*.ngrok.io"]}},
    {deny: {path: ["**/.env*", "**/.aws/credentials"]}}
  ],
  external_roots: [
    {path: "/opt/reference", access: "read"},
    {path: "/tmp/harn-approved", access: "read_write"}
  ]
}
```

Policies compose
across nested scopes with most-restrictive intersection: auto-deny and
require-approval take the union, while `auto_approve` and
`write_path_allowlist` take the intersection. `external_roots` also take the
intersection, and a root both scopes name keeps the narrower mode. Rule lists
concatenate and retain deny/ask/allow precedence; repeat limits keep the
smaller threshold.

Example (`agent.harn`):

```harn
pipeline main(harness: Harness) {
  let tools = tool_registry()
  tools = tool_define(tools, "greet", "Greet someone", {
    parameters: { name: {type: "string"} },
    returns: {type: "string"},
    handler: { args -> "Hello, ${args.name}!" }
  })
  harness.tools.mcp_tools(tools)

  harness.tools.mcp_resource({
    uri: "docs://readme",
    name: "README",
    text: "# My Agent\nA demo MCP server."
  })

  harness.tools.mcp_resource_template({
    uri_template: "config://{key}",
    name: "Config Values",
    handler: { args -> "value for ${args.key}" }
  })

  harness.tools.mcp_prompt({
    name: "review",
    description: "Code review prompt",
    arguments: [{ name: "code", required: true }],
    handler: { args -> "Please review:\n${args.code}" }
  })
}
```

Run as an MCP server:

```bash
harn serve mcp agent.harn
```

Configure in Claude Desktop (`claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "my-agent": {
      "command": "harn",
      "args": ["serve", "mcp", "agent.harn"]
    }
  }
}
```

Notes:

- `harness.tools.mcp_tools(registry)` (or the alias `mcp_serve`) must be called to register tools.
- Resources, resource templates, and prompts are registered individually.
- All `print`/`println` output goes to stderr (stdout is the MCP transport in stdio mode).
- The server defaults to stable MCP `2026-07-28` over stdio and Streamable HTTP and negotiates all earlier released versions.
- Tool handlers receive arguments as a dict and should return a string result.
- Prompt handlers receive arguments as a dict and return a string (single
  user message) or a list of `{role, content}` dicts.
- Resource template handlers receive URI template variables as a dict and
  return the resource text.

## Workflow and orchestration builtins

These builtins expose Harn's typed orchestration runtime.

### Workflow graph and planning

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `workflow_graph(config)` | config: dict | workflow graph | Normalize a workflow definition into the typed workflow IR |
| `workflow_validate(graph, ceiling?)` | graph: workflow, ceiling: dict (optional) | dict | Validate graph structure and capability ceilings |
| `workflow_inspect(graph, ceiling?)` | graph: workflow, ceiling: dict (optional) | dict | Return graph plus validation summary |
| `workflow_clone(graph)` | graph: workflow | workflow graph | Clone a workflow and append an audit entry |
| `workflow_insert_node(graph, node, edge?)` | graph, node, edge | workflow graph | Insert a node and optional edge |
| `workflow_replace_node(graph, node_id, node)` | graph, node_id, node | workflow graph | Replace a node definition |
| `workflow_rewire(graph, from, to, branch?)` | graph, from, to, branch | workflow graph | Rewire an edge |
| `workflow_set_model_policy(graph, node_id, policy)` | graph, node_id, policy | workflow graph | Set per-node model policy |
| `workflow_set_context_policy(graph, node_id, policy)` | graph, node_id, policy | workflow graph | Set per-node context policy |
| `workflow_set_auto_compact(graph, node_id, policy)` | graph, node_id, policy | workflow graph | Set per-node auto-compaction policy |
| `workflow_set_output_visibility(graph, node_id, visibility)` | graph, node_id, visibility | workflow graph | Set per-node output-visibility filter (`"public"`/`"public_only"`/nil) |
| `workflow_policy_report(graph, ceiling?)` | graph, ceiling: dict (optional) | dict | Inspect workflow/node policies against an explicit or builtin ceiling |
| `workflow_diff(left, right)` | left, right | dict | Compare two workflow graphs |
| `workflow_commit(graph, reason?)` | graph, reason | workflow graph | Validate and append a commit audit entry |

### Workflow execution and run records

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `workflow_execute(task, graph, artifacts?, options?)` | task, graph, artifacts, options | dict | Execute a workflow and persist a run record |
| `harness.obs.run_record(payload)` | payload: dict | run record | Construct or normalize a run record. Harn replaces any input execution identity with the active VM owner and rejects invalid evidence or a missing owner. |
| `harness.fs.run_record_save(run, path?)` | run, path | dict | Persist a run record |
| `harness.fs.run_record_load(path)` | path: string | run record | Load a run record from disk |
| `harness.fs.load_run_tree(path)` | path: string | dict | Load a persisted run with delegated child-run lineage |
| `run_record_fixture(run)` | run | replay fixture | Derive a replay/eval fixture from a saved run |
| `run_record_eval(run, fixture?)` | run, fixture | dict | Evaluate a run against an embedded or explicit fixture |
| `run_record_eval_suite(cases)` | cases: list | dict | Evaluate a list of `{run, fixture?, path?}` cases as a regression suite |
| `run_record_diff(left, right)` | left, right | dict | Compare two run records and summarize stage/status deltas |
| `eval_pack_manifest(payload)` | payload: dict | dict | Normalize an eval pack manifest |
| `eval_pack_validate_split(manifest)` | manifest: dict | dict | Validate an eval pack split declaration |
| `harness.runtime.eval_pack_run(manifest, options?)` | manifest: dict, options: dict | dict | Evaluate replay or live-verify eval pack cases with trial-level ledger resume |
| `harness.runtime.eval_ledger_read(options?)` | options: dict | dict | Read durable eval-ledger rows |
| `harness.runtime.eval_ledger_append_rows(rows, options?)` | rows: list or dict, options: dict | dict | Append idempotent eval-ledger rows |
| `harness.runtime.eval_ledger_append_unique_case_rows(rows, options?)` | rows: list or dict, options: dict | dict | Append eval-ledger rows keyed by case/trial fingerprints |
| `harness.runtime.eval_ledger_prior_commit_rows(options)` | options: dict | dict | Read latest prior-commit eval rows and fingerprint mismatches |
| `harness.runtime.eval_ledger_resolve_resume_plan(manifest, options?)` | manifest: dict, options: dict | dict | Resolve which eval-pack trial cells will run or be skipped |
| `skill_induce(payload)` | payload: dict | dict | Induce replay-gated `SKILL.md` candidates from crystallization traces |
| `persona_eval_ladder_manifest(payload)` | payload: dict | dict | Normalize a persona eval timeout/budget ladder manifest |
| `harness.runtime.persona_eval_ladder_run(manifest)` | manifest: dict | dict | Run a persona eval ladder and write per-tier transcript, receipt, and summary artifacts |
| `eval_suite_manifest(payload)` | payload: dict | dict | Normalize a grouped eval suite manifest |
| `harness.runtime.eval_suite_run(manifest)` | manifest: dict | dict | Evaluate a manifest of saved runs, fixtures, and optional baselines |
| `friction_event(payload)` | payload: dict | dict | Normalize a redacted friction event for repeated queries, clarifications, approval stalls, missing context, handoffs, tool gaps, failed assumptions, expensive deterministic steps, or human hypotheses |
| `harness.obs.friction_record(payload, options?)` | payload: dict, options: dict | dict | Record a friction event to the process-local buffer, append JSONL with `log_path`/`HARN_FRICTION_LOG`, or no-op when `enabled: false` |
| `harness.obs.friction_events()` | — | list | Return process-local friction events recorded in the current VM |
| `harness.obs.friction_clear()` | — | nil | Clear process-local friction events |
| `context_pack_manifest(payload)` | payload: dict | dict | Validate and normalize a context-pack manifest |
| `context_pack_manifest_parse(src)` | src: TOML or JSON string | dict | Parse and validate a context-pack manifest |
| `context_pack_suggestions(events?, options?)` | events: list or `{events}`, options: dict | list | Generate candidate context-pack/workflow suggestions from repeated friction evidence |
| `friction_eval_fixture(fixture)` | fixture: `{events, options?, expected_suggestions?}` | dict | Evaluate a repeated-friction fixture and assert expected context-pack suggestions |
| `eval_metric(name, value, metadata?)` | name: string, value: any, metadata: dict | nil | Record a named metric into the eval metric store |
| `eval_metrics()` | — | list | Return all recorded eval metrics as `{name, value, metadata?}` dicts |

`workflow_execute` options currently include:

- `max_steps`
- `persist_path`
- `resume_path`
- `resume_run`
- `replay_path`
- `replay_run`
- `replay_mode` (`"deterministic"` currently replays saved stage fixtures)
- `parent_run_id`
- `root_run_id`
- `execution` (`{cwd?, env?, worktree?}` for isolated delegated execution)
- `audit` (seed mutation-session metadata for trust/audit grouping)
- `mutation_scope`
- `approval_policy` (declarative tool approval policy; see below)

`verify` nodes may also define execution checks inside `node.verify`, including:

- `command` to execute via the host shell in the current execution context
- `assert_text` to require visible output to contain a substring
- `expect_status` to require a specific exit status

Workflow node `retry_policy.max_attempts` counts total attempts for VM-executed
stage paths such as command/compact/manual stages, subagent, fork/join,
condition, reduce, escalation, map branches, and deterministic command
verification. Attempts stop on first success, record every attempt, and return
the final failed/error attempt when exhausted. Agent-backed stages still rely on
their `agent_loop`/LLM retry and iteration policies. Backoff fields are
normalized but are not yet used to sleep between attempts.

### Workflow messaging and lifecycle

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `workflow.signal(target, name, payload?)` | target, name: string, payload: any | dict | Enqueue a fire-and-forget signal message for a workflow |
| `workflow.query(target, name)` | target, name: string | any | Read the last published query value, or `nil` when absent |
| `workflow.publish_query(target, name, value?)` | target, name: string, value: any | dict | Publish or replace a named query value for a workflow |
| `workflow.update(target, name, payload?, options?)` | target, name: string, payload: any, options: dict | any | Enqueue an update request and wait for a matching response |
| `workflow.receive(target, timeout_ms?)` | target, timeout_ms: int (optional) | typed record or nil | Pop the next queued message, optionally waiting up to `timeout_ms` |
| `workflow.respond_update(target, request_id, value, name?)` | target, request_id: string, value: any, name: string (optional) | dict | Fulfill a pending workflow update request |
| `workflow.pause(target)` | target | dict | Mark a workflow paused and enqueue a control message |
| `workflow.resume(target)` | target | dict | Mark a workflow resumed and enqueue a control message |
| `workflow.status(target)` | target | dict | Return mailbox/generation status for a workflow |
| `workflow.continue_as_new(target)` | target | dict | Advance the workflow generation and clear pending update responses |
| `harness.runtime.continue_as_new(target)` | target | dict | Top-level alias for `workflow.continue_as_new(...)` |

`target` may be either a workflow-id string or a dict containing
`workflow_id` / `workflow`. The dict form may also include `base_dir`,
`persisted_path`, or `path`; when a persisted run path is provided, Harn
derives the workflow root from the run's parent workspace automatically.

Workflow message state is persisted under
`.harn/workflows/<workflow_id>/state.json` relative to the resolved base
directory. `workflow.update(...)` polls for a response until
`options.timeout_ms` elapses; the default is `30000`.

### Tool lifecycle hooks

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.tools.register_hook(config)` | config: dict | nil | Register a pre/post hook for tool calls matching `pattern` (glob). `deny` string blocks matching tools; `max_output` int truncates results; `pre`/`post` closures can return tool actions or reminder effects |
| `harness.tools.clear_hooks()` | none | nil | Remove all registered tool hooks |

### Session lifecycle hooks

`harness.agent.register_session_hook(event, handler)` (or
`harness.agent.register_session_hook(event, pattern, handler)`) wires a callback
into the whole-session turn loop. Events: `session_start`,
`session_end`, `user_prompt_submit`, `pre_compact`, `post_compact`,
`post_turn`, `permission_asked`, `permission_replied`, `file_edited`,
`session_error`, `session_idle`. The handler receives `(harness, event)`, where
`harness` is the root `Harness` authority for this runtime entry boundary and
`event` is a typed dict (`{event, session: {id}, ...}`). Pass the narrowest
sub-handle needed by any helper the callback invokes. The handler returns:

- `nil` or `true` — allow the operation to proceed.
- `{block: true, reason}` — veto the operation (honoured for
  `user_prompt_submit` and `pre_compact`).
- `{decision: "allow"|"deny", reason}` — short-circuit a
  `permission_asked` decision.

Each invocation is recorded on the active session transcript under
the `hook_call`, `hook_returned`, and `hook_vetoed` event kinds, so
replay tooling reproduces the same control flow.
For slow background context work, return a receipt from
`std/context/maintenance` and let the host-owned queue run the job.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.agent.register_session_hook(event, pattern?, handler)` | event: string, pattern: string?, handler: `(Harness, event) -> value` | nil | Register a session-level lifecycle hook |
| `harness.agent.clear_session_hooks()` | none | nil | Remove all registered session-level hooks |
| `harness.fs.notify_file_edited(path, metadata?)` | path: string, metadata: dict? | nil | Explicitly queue a `file_edited` notification; successful standard filesystem mutations also queue automatically. Hooks fire at the next agent-loop turn boundary. |

### Reminder providers

`agent_loop(harness, ...)` enables canonical reminder providers by default.
Use `reminders: false` to disable all providers or
`reminders: {providers: ["-token_pressure"]}` to opt out by provider id.
Bare `harness.llm.call(...)` does not fire reminder providers.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.agent.register_reminder_provider(config)` | config: dict | nil | Register a Harn-defined reminder provider. `config.id` is a string, `config.subscribes_to` is an event string or list, and `config.evaluate(ctx)` returns a reminder effect/spec/list or `nil`. |
| `harness.agent.clear_reminder_providers()` | none | nil | Remove user-defined reminder providers. Canonical stdlib providers remain available through `agent_loop` unless disabled with `reminders`. |

### Context and compaction utilities

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `assemble_context(options)` | options: dict | dict | Pack artifacts into a token-budgeted slice of chunks with pluggable ranking, cross-artifact dedup, microcompact chunking, and per-chunk observability. See [Adaptive context assembly](#adaptive-context-assembly) below |
| `estimate_tokens(messages)` | messages: list | int | Estimate token count for a message list (chars / 4 heuristic) |
| `microcompact(text, max_chars?)` | text, max_chars (default 20000) | string | Snip oversized text, keeping head and tail with a marker |
| `select_artifacts_adaptive(artifacts, policy)` | artifacts: list, policy: dict | list | Deduplicate, microcompact oversized artifacts, then select with token budget |
| `harness.agent.transcript_auto_compact(messages, options?)` | messages: list, options: dict | dict | Run the same transcript auto-compaction pipeline used by `agent_loop`; returns `{ messages, archived, summary }` |

`std/context` also provides the host-neutral
`harn.context_artifact.v1` envelope for durable repository context. Hosts use
`context_artifact(...)` to normalize kind, scope/path, language, role/task
applicability, freshness, confidence, provenance, source hashes, token
estimate, body text, and redaction/sensitivity metadata. The companion helpers
`context_artifact_rank`, `context_artifact_dedupe`, `context_artifact_merge`,
`context_artifact_budget`, and `context_artifact_select` implement the portable
rank/dedupe/merge/budget pass before a host feeds selected artifacts into
`assemble_context` or directly into a prompt.

`context_render_artifacts(...)` renders the same envelope as Markdown, XML,
plain text, or compact lines. With `variant: "auto"`, it uses the same provider
capability flags as logical prompt sections: `prefers_xml_scaffolding` selects
XML and `prefers_markdown_scaffolding` selects Markdown. Existing Burin
`.burin/context-digests` markdown files can be wrapped in-place with
`context_artifact_from_burin_digest(path, body, options?)` during migration.

#### Adaptive context assembly

`assemble_context` is the within-selection complement to
`transcript_auto_compact`. Where transcript compaction shrinks an
ongoing conversation, `assemble_context` re-packs the next turn's
artifacts into a fixed token budget:

1. Chunk oversized artifacts at paragraph / line boundaries.
2. Dedup chunks across artifacts (exact text match or trigram Jaccard).
3. Rank by recency, keyword overlap against `query`, or a host ranker
   closure.
4. Pack greedy into `budget_tokens`, reporting why each chunk was
   included or dropped.

Options dict:

| Key | Type | Default | Meaning |
|---|---|---|---|
| `artifacts` | `list[artifact]` | required | Source set. Each entry is normalized via `artifact(...)`. |
| `budget_tokens` | int | `8000` | Hard cap on packed tokens. |
| `dedup` | `"none"` / `"chunked"` / `"semantic"` | `"chunked"` | Exact-text hash (`"chunked"`) or trigram Jaccard overlap (`"semantic"`). |
| `semantic_overlap` | float | `0.85` | Jaccard threshold when `dedup: "semantic"`. |
| `strategy` | `"recency"` / `"relevance"` / `"round_robin"` | `"relevance"` | Packing order. |
| `query` | string | nil | Used by the default relevance ranker (keyword overlap + density). |
| `microcompact_threshold` | int | `2000` | Artifacts above this many tokens are chunked. |
| `ranker_callback` | `closure(query, chunks) → list[float]` | nil | Host-supplied ranker. Returns a score per chunk in the same order as the `chunks` input. Only invoked when `strategy: "relevance"`. |

Returned record:

- `chunks: list[chunk]` — selected chunks in pack order. Each carries
  `id`, `artifact_id`, `artifact_kind`, `title`, `source`, `text`,
  `estimated_tokens`, `chunk_index`, `chunk_count`, and `score`.
  `chunk.id = "{artifact_id}#{sha256(text)[..16]}"` — stable and
  content-addressed, so the same input always produces the same id
  across runs for replay diffing.
- `included: list[summary]` — per-artifact `{artifact_id,
  artifact_kind, chunks_included, chunks_total, tokens_included}`.
- `dropped: list[exclusion]` — per-exclusion `{artifact_id, chunk_id,
  reason, detail}`. Reasons include `"no_text"`, `"empty_text"`,
  `"duplicate"`, `"budget_exceeded"`.
- `reasons: list[rationale]` — per-chunk `{chunk_id, artifact_id,
  strategy, score, included, reason}`. Use this to surface "why was
  this in the prompt?" in observability dashboards.
- `total_tokens`, `budget_tokens`, `strategy`, `dedup` echo the
  packing configuration for downstream tooling.

Integration hook: a workflow node may carry `context_assembler: {...}`
in its declaration. When set, `execute_stage_node` routes the
pre-selected artifacts through `assemble_context` and renders the
packed chunks as the stage's prompt context, replacing the default
`render_artifacts_context` output. Scripts that call `agent_loop`
directly can do the same manually: call `assemble_context` on their
artifact list and bake the packed chunks into the system prompt.

### Delegated workers

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `spawn_agent(config)` | config: dict | dict | Start a worker from a workflow graph or delegated stage config |
| `sub_agent_request(task, options?)` | task: string, options: dict | dict | Build the normalized child-agent request that `sub_agent_run` sends to the host execution primitive |
| `sub_agent_run(task, options?)` | task: string, options: dict | dict | Run an isolated child agent loop and return a clean envelope `{ok, status, summary, artifacts, evidence_added, tokens_used, budget_exceeded, data, error, session_id, transcript}`; with `background: true`, returns an agent-handle summary |
| `agent_lifecycle_tools(registry?, options?)` | registry: dict or nil, options: dict or nil | dict | Add model-facing lifecycle tools. Always registers `agent_await_resumption`; registers `subagent_pause`, `subagent_resume`, and `subagent_stop` when `{subagents: true}` / `{subagent_tools: true}` is set or the registry already exposes a subagent tool |
| `send_input(handle, task)` | handle, task | dict | Re-run a completed worker with a new task, carrying forward worker state where applicable |
| `suspend_agent(worker, reason?, options?)` | worker, reason, options | dict | Cooperatively suspend a worker, persist a resumable snapshot, and return `status: "suspended"` with `suspension` metadata |
| `resume_agent(worker_or_snapshot, resume_input?, continue_transcript?)` | worker or snapshot, input, bool | dict | Resume a suspended worker, optionally with new input; set `continue_transcript=false` to resume from the prior summary plus new input only |
| `agent_stop(worker, options?)` | worker, options | dict | Stop a worker. `{graceful: true}` returns a recursive handoff summary before emitting `WorkerStopped`; omitted or `false` hard-cancels |
| `parse_resume_conditions(conditions?)` | conditions | dict or nil | Validate and normalize `ResumeConditions` for self-parking agents and `spawn_agent({options: {resume_when}})` using the trigger-spec validator |
| `wait_agent(handle_or_list)` | handle or list | dict or list | Wait for one worker or a list of workers to finish |
| `close_agent(handle)` | handle | dict | Cancel a worker and mark it terminal |
| `list_agents()` | none | list | List worker summaries tracked by the current runtime |

`spawn_agent(...)` accepts either:

- `{task, graph, artifacts?, options?, name?, wait?}` for typed workflow runs
- `{task, node, artifacts?, transcript?, name?, wait?}` for delegated stage runs
- Either shape may also include `policy: <capability_policy>` to narrow the
  worker's inherited execution ceiling.
- Either shape may also include `tools: ["name", ...]` as shorthand for a
  worker policy that only allows those tool names.
- Either shape may also include `execution: {cwd?, env?, worktree?}` where
  `worktree` accepts `{repo, path?, branch?, base_ref?, cleanup?}`.
- Either shape may also include `audit: {session_id?, parent_session_id?, mutation_scope?, approval_policy?}`

Worker configs may also include `carry` to control continuation behavior:

- `carry: {artifacts: "inherit" | "none" | <context_policy>}`
- `carry: {resume_workflow?: bool, persist_state?: bool}`

To give a spawned worker prior conversation context, open a session
before spawning and set `model_policy.session_id` on the worker's node.
Use `harness.agent.fork(parent)` if the worker should start from a
branch of an existing conversation; `harness.agent.reset(id)` before
the call if you want a fresh run with the same id.

Workers return handle dicts with an `id`, lifecycle timestamps, `status`,
`mode`, result/error fields, transcript presence, produced artifact count,
snapshot/child-run paths, immutable original `request` metadata, normalized
`provenance`, and `audit` mutation-session metadata when available.
The `request` object preserves canonical `research_questions`,
`action_items`, `workflow_stages`, and `verification_steps` arrays when the
caller supplied them.
When a worker-scoped policy denies a tool call, the agent receives a structured
tool result payload: `{error: "permission_denied", tool: "...", reason: "..."}`.

`sub_agent_run(task, options?)` is the lighter-weight context-firewall primitive.
It builds a Harn-owned `sub_agent_request(...)`, starts a child session through
the host execution primitive, runs a full `agent_loop`, and returns only a
single typed envelope to the parent:

- `summary`, `artifacts`, `evidence_added`, `tokens_used`, `budget_exceeded`,
  `session_id`, and optional `data`
- `ok: false` plus `error: {category, message, tool?}` when the child fails or
  hits a capability denial
- `background: true` returns a normal worker handle whose `mode` is `sub_agent`

Options mirror `agent_loop` where relevant (`provider`, `model`, `tools`,
`tool_format`, `max_iterations`, `token_budget`, `policy`, `approval_policy`,
`session_id`, `system`) and also accept:

- `allowed_tools: ["name", ...]` to narrow the child tool registry and
  capability ceiling
- `reminder_propagation: [...]` to explicitly seed inherited system reminders;
  when omitted, pending parent reminders are filtered by their `propagate`
  policy and inherited automatically
- `output: "json"` to parse structured child JSON into `data` from the
  final successful transcript when possible
- `returns: {schema: ...}` to validate that structured child JSON against a
  schema

### Artifacts and context

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `artifact(payload)` | payload: dict | artifact | Normalize a typed artifact/resource |
| `harness.agent.artifact_emit(kind, spec, options?)` | kind, spec, options | dict | Validate and emit a declarative renderable artifact, file-reference, or artifact-manifest event for the current agent session |
| `artifact_derive(parent, kind, extra?)` | parent, kind, extra | artifact | Derive a new artifact from a prior one |
| `artifact_select(artifacts, policy?)` | artifacts, policy | list | Select artifacts under context policy and budget |
| `artifact_context(artifacts, policy?)` | artifacts, policy | string | Render selected artifacts into context |
| `artifact_workspace_file(path, content, extra?)` | path, content, extra | artifact | Build a normalized workspace-file artifact with path provenance |
| `artifact_workspace_snapshot(paths, summary?, extra?)` | paths, summary, extra | artifact | Build a workspace snapshot artifact for host/editor context |
| `artifact_editor_selection(path, text, extra?)` | path, text, extra | artifact | Build an editor-selection artifact from host UI state |
| `artifact_verification_result(title, text, extra?)` | title, text, extra | artifact | Build a verification-result artifact |
| `artifact_test_result(title, text, extra?)` | title, text, extra | artifact | Build a test-result artifact |
| `artifact_command_result(command, output, extra?)` | command, output, extra | artifact | Build a command-result artifact with structured output |
| `artifact_diff(path, before, after, extra?)` | path, before, after, extra | artifact | Build a unified diff artifact from before/after text |
| `artifact_git_diff(diff_text, extra?)` | diff_text, extra | artifact | Build a git-diff artifact from host/tool output |
| `artifact_diff_review(target, summary?, extra?)` | target, summary, extra | artifact | Build a diff-review artifact linked to a diff/patch target |
| `artifact_review_decision(target, decision, extra?)` | target, decision, extra | artifact | Build an accept/reject review-decision artifact linked by lineage |
| `artifact_patch_proposal(target, patch, extra?)` | target, patch, extra | artifact | Build a proposed patch artifact linked to an existing target |
| `artifact_verification_bundle(title, checks, extra?)` | title, checks, extra | artifact | Bundle structured verification checks into one review artifact |
| `artifact_apply_intent(target, intent, extra?)` | target, intent, extra | artifact | Record an apply or merge intent linked to a reviewed artifact |

Core artifact kinds commonly used by the runtime include `resource`,
`workspace_file`, `workspace_snapshot`, `editor_selection`, `summary`,
`transcript_summary`, `diff`, `git_diff`, `patch`, `patch_set`,
`patch_proposal`, `diff_review`, `review_decision`, `verification_bundle`,
`apply_intent`, `test_result`, `verification_result`, `command_result`,
and `plan`.

### Sessions

Sessions are the first-class resource for agent-loop conversations.
They own a transcript history, closure subscribers, and a lifecycle.
See the [Sessions](./sessions.md) chapter for the full model.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `harness.agent.open(id?)` | id: string or nil | string | Idempotent open; `nil` mints a UUIDv7 |
| `harness.agent.exists(id)` | id | bool | Safe on unknown ids |
| `harness.agent.current_id()` | none | string or nil | Returns the innermost active session id, or `nil` outside any active session |
| `harness.agent.length(id)` | id | int | Message count; errors on unknown id |
| `harness.agent.snapshot(id)` | id | dict or nil | Read-only transcript snapshot plus `length`, `created_at`, `system_prompt`, `tool_format`, `actor_chain`, `parent_id`, `child_ids`, and `branched_at_event_index` |
| `harness.agent.ancestry(id)` | id | dict or nil | Returns `{parent_id, child_ids, root_id}` for the current in-VM lineage |
| `harness.agent.actor_chain(id?)` | id: string or nil | dict or nil | Returns the RFC 8693 `{sub, act}` actor chain for `id`, or for the current active session when `id` is omitted |
| `actor_chain_validate_scope_attenuation(chain, opts?)` | chain: dict, opts: dict | dict | Validates monotonic actor-chain scopes. `opts` accepts `policy`, `raise`, `alert`, and `trace_id`; violations raise an auth error unless `raise` is `false` |
| `harness.agent.reset(id)` | id | nil | Wipes history; preserves id and subscribers |
| `harness.agent.fork(src, dst?)` | src, dst | string | Copies transcript, sets `dst.parent_id`, and appends `dst` to `src.child_ids` |
| `harness.agent.fork_at(src, keep_first, dst?)` | src, keep_first: int, dst | string | Forks then keeps the first `keep_first` messages on the child; records `branched_at_event_index` |
| `harness.agent.trim(id, keep_last)` | id, keep_last: int | int | Retain last `keep_last` messages; returns kept count |
| `harness.agent.compact(id, opts)` | id, opts: dict | int | Runs the LLM/truncate/observation-mask/custom compactor; custom strategies use `custom_compactor`, `mask_callback`, or `compress_callback` closures |
| `harness.agent.inject(id, message)` | id, message: dict | nil | Appends `{role, content, …}`; missing `role` errors |
| `harness.agent.seed_from_jsonl(jsonl_path, opts?)` | jsonl_path: string, opts: dict | dict | Create a new session from a replayable `llm_transcript.jsonl` sidecar. Options: `truncate_to_last`, `drop_tool_calls`, `rename_session`, `validate`, `provider`, `model`, `source_agent`, `source_session_id`, `source_kind`, `source_label`, `source_provenance`, `recommend_compaction` |
| `harness.agent.close(id, status?)` | id, optional status string/dict | nil | Evicts immediately regardless of LRU cap and records an `agent_session_closed` event with the close reason |

Pair with `agent_loop(harness, ..., {session_id: id, ...})`: prior messages load
as prefix and the final transcript is persisted back on exit.

### Transcript lifecycle

Lower-level transcript primitives. Most callers should prefer sessions;
these remain useful for building synthetic transcripts, replay fixtures,
and offline analysis.

| Function | Parameters | Returns | Description |
|---|---|---|---|
| `transcript(metadata?)` | metadata: any | transcript | Create an empty transcript |
| `transcript_messages(transcript)` | transcript | list | Return transcript messages |
| `transcript_assets(transcript)` | transcript | list | Return transcript asset descriptors |
| `transcript_add_asset(transcript, asset)` | transcript, asset | transcript | Register a durable asset reference on a transcript |
| `transcript_events(transcript)` | transcript | list | Return canonical transcript events |
| `transcript_events_by_kind(transcript, kind)` | transcript, kind | list | Filter transcript events by their `kind` field |
| `transcript_reminder_event(reminder)` | reminder: dict | typed event record | Build a normalized `system_reminder` event (see [System reminders](./system-reminders.md)). Reminder injection and clearing live in [Transcript helpers](#transcript-helpers) above. |
| `transcript_suspension_event(suspension)` | suspension: dict | typed event record | Build a `suspension` lifecycle envelope retaining the supplied JSON payload |
| `transcript_resumption_event(resumption)` | resumption: dict | typed event record | Build a `resumption` lifecycle envelope retaining the supplied JSON payload |
| `transcript_drain_decision_event(drain)` | drain: dict | typed event record | Build a `drain_decision` lifecycle envelope retaining the supplied JSON payload |
| `transcript_stats(transcript)` | transcript | dict | Count messages, tool calls, and visible events on a transcript |
| `transcript_summary(transcript)` | transcript | string or nil | Return transcript summary |
| `transcript_fork(transcript, options?)` | transcript, options | transcript | Fork transcript state |
| `transcript_reset(options?)` | options | transcript | Start a fresh active transcript with optional metadata |
| `transcript_archive(transcript)` | transcript | transcript | Mark transcript archived and append an internal lifecycle event |
| `transcript_abandon(transcript)` | transcript | transcript | Mark transcript abandoned and append an internal lifecycle event |
| `transcript_resume(transcript)` | transcript | transcript | Mark transcript active again and append an internal lifecycle event |
| `harness.agent.compact_transcript(transcript, options?)` | transcript, options | transcript | Compact a transcript with the runtime compaction engine, including reminder TTL/dedupe/preserve handling and `strategy: "custom"` plus `custom_compactor(messages, reminders)` |
| `harness.agent.transcript_auto_compact(messages, options?)` | messages, options | dict | Apply the agent-loop compaction pipeline to a message list; returns `{ messages, archived, summary }` |
| `transcript_render_visible(transcript)` | transcript | string | Render only public/human-visible messages |
| `transcript_render_full(transcript)` | transcript | string | Render the full execution history |

The four lifecycle event builders return `id`, `kind`, `role`, `visibility`,
`text`, and typed text `blocks`. The reminder builder also returns a normalized
`reminder` record mirrored in `metadata`. The other builders retain arbitrary
JSON in their lifecycle slot and `metadata`; decode that payload with
`schema_parse(value, schema_of(T))` before requiring lifecycle-specific fields.

Transcript messages may now carry structured block content instead of plain
text. Use `add_user(...)`, `add_assistant(...)`, or `add_message(...)` with a
list of blocks such as `{type: "text", text: "..."}`,
`{type: "image", asset_id: "..."}`, `{type: "file", asset_id: "..."}`, and
`{type: "tool_call", ...}`, with per-block
`visibility: "public" | "internal" | "private"`. Durable media belongs in
`transcript.assets`, while message/event blocks should reference those assets
by id or path.
