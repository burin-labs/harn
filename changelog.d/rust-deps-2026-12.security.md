- Update the December Rust dependency group, including Wasmtime 51, jsonwebtoken 12, reedline 0.53,
  rusqlite 0.43, notify 9, and the tree-sitter grammars.
- Move `curve25519-dalek` to 5.1.0, `serde_json` to 1.0.157, and Wasmtime to 51.0.1 to clear the
  RustSec advisories open against the previous versions.
- `jwt_verify` with `HS256` now throws `invalid HS256 secret` for an empty key instead of verifying
  against it.
- `match_path` character classes never match `/` (globset 0.4.22, matching git): `a[/]b` and `a[!x]b` no longer
  match `a/b`.
