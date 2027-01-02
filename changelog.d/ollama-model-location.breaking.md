- The public Rust struct `OllamaReadinessResult` gains the field
  `installed: Vec<OllamaListedModel>`. Harn scripts need no change.

  Migration: add `installed: Vec::new()` to `OllamaReadinessResult` struct
  literals, and the field or `..` to patterns that list every field.
