- Update the December Rust dependency group, including Wasmtime 51, jsonwebtoken 12, reedline 0.53,
  notify 9, croner 5, and the tree-sitter grammars.
- `jwt_verify` with `HS256` now throws `invalid HS256 secret` for an empty key instead of verifying
  against it.
- `match_path` character classes never match `/` (globset 0.4.22, matching git): `a[/]b` and `a[!x]b` no longer
  match `a/b`.
