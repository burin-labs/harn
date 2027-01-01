use crate::value::VmDictExt;
use crate::value::VmValue;

use super::canonicalize::{SubschemaShape, SUBSCHEMA_KEYWORDS};

pub(crate) fn merge_schema_dicts(
    base: &crate::value::DictMap,
    overrides: &crate::value::DictMap,
) -> crate::value::DictMap {
    let mut merged = base.clone();
    for (key, value) in overrides {
        merged.insert(key.clone(), value.clone());
    }
    merged
}

/// Rewrite the schemas held by each canonical keyword `selects` accepts.
fn map_subschemas(
    schema: &mut crate::value::DictMap,
    selects: impl Fn(&str) -> bool,
    rewrite: impl Fn(&crate::value::DictMap) -> crate::value::DictMap,
) {
    let rewrite = |value: &VmValue| match value.as_dict() {
        Some(schema) => VmValue::dict(rewrite(schema)),
        None => value.clone(),
    };
    for (name, _, shape) in SUBSCHEMA_KEYWORDS {
        if !selects(name) {
            continue;
        }
        let next = match (schema.get(*name), shape) {
            (Some(VmValue::List(schemas)), _) => {
                VmValue::list(schemas.iter().map(rewrite).collect())
            }
            (Some(VmValue::Dict(schemas)), SubschemaShape::Map) => VmValue::dict(
                schemas
                    .iter()
                    .map(|(key, value)| (key.clone(), rewrite(value)))
                    .collect::<crate::value::DictMap>(),
            ),
            (Some(value @ VmValue::Dict(_)), _) => rewrite(value),
            _ => continue,
        };
        schema.put(name, next);
    }
}

/// Drop every demand that a field be present. `not` and `if` keep theirs:
/// loosening a negation or a condition would tighten the schema, and so would
/// letting more items count toward `maxContains`. Definitions stay as declared,
/// since a reference may mean the full type.
pub(crate) fn schema_partial_dict(schema: &crate::value::DictMap) -> crate::value::DictMap {
    let mut partial = schema.clone();
    for keyword in ["required", "dependent_required", "min_properties"] {
        partial.remove(keyword);
    }
    map_subschemas(
        &mut partial,
        |name| match name {
            "not" | "if" | "definitions" | "$defs" => false,
            "contains" => !schema.contains_key("max_contains"),
            _ => true,
        },
        schema_partial_dict,
    );
    partial
}

pub(crate) fn schema_pick_dict(
    schema: &crate::value::DictMap,
    keys: &[String],
) -> crate::value::DictMap {
    retain_fields(schema, &|field| keys.iter().any(|key| key == field))
}

pub(crate) fn schema_omit_dict(
    schema: &crate::value::DictMap,
    keys: &[String],
) -> crate::value::DictMap {
    retain_fields(schema, &|field| !keys.iter().any(|key| key == field))
}

/// Forget the fields `keeps` refuses, here and in each schema that applies to
/// the same object.
fn retain_fields(
    schema: &crate::value::DictMap,
    keeps: &dyn Fn(&str) -> bool,
) -> crate::value::DictMap {
    let kept_names = |names: &VmValue| match names {
        VmValue::List(names) => VmValue::list(
            names
                .iter()
                .filter(|name| keeps(&name.display()))
                .cloned()
                .collect(),
        ),
        other => other.clone(),
    };
    let mut kept = schema.clone();
    for keyword in ["properties", "dependent_required", "dependent_schemas"] {
        if let Some(VmValue::Dict(fields)) = schema.get(keyword) {
            let fields: crate::value::DictMap = fields
                .iter()
                .filter(|(field, _)| keeps(field))
                .map(|(field, value)| {
                    let value = match keyword {
                        "dependent_required" => kept_names(value),
                        _ => value.clone(),
                    };
                    (field.clone(), value)
                })
                .collect();
            kept.put(keyword, VmValue::dict(fields));
        }
    }
    if let Some(required) = schema.get("required") {
        kept.put("required", kept_names(required));
    }
    map_subschemas(
        &mut kept,
        |name| {
            matches!(
                name,
                "union" | "all_of" | "then" | "else" | "dependent_schemas"
            )
        },
        |schema| retain_fields(schema, keeps),
    );
    kept
}
