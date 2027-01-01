pub use crate::value::json::json_to_vm_value;
use crate::value::VmDictExt;
use std::collections::BTreeSet;

use crate::value::VmValue;

use super::limits::{with_schema_depth, SchemaTraversal};
use super::type_check::schema_type_name;
use super::{schema_bool, schema_number, vm_value_to_serde_json};

/// How a keyword holds the schemas beneath it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SubschemaShape {
    Schema,
    Map,
    List,
}

/// Every keyword that holds schemas, as `(canonical name, JSON Schema name,
/// shape)`. Canonicalization, export, the reference walk, and the validator
/// preparation pass all read this table.
pub(super) const SUBSCHEMA_KEYWORDS: &[(&str, &str, SubschemaShape)] = &[
    ("properties", "properties", SubschemaShape::Map),
    ("items", "items", SubschemaShape::Schema),
    (
        "additional_properties",
        "additionalProperties",
        SubschemaShape::Schema,
    ),
    ("union", "anyOf", SubschemaShape::List),
    ("all_of", "allOf", SubschemaShape::List),
    ("not", "not", SubschemaShape::Schema),
    ("if", "if", SubschemaShape::Schema),
    ("then", "then", SubschemaShape::Schema),
    ("else", "else", SubschemaShape::Schema),
    ("prefix_items", "prefixItems", SubschemaShape::List),
    ("contains", "contains", SubschemaShape::Schema),
    ("property_names", "propertyNames", SubschemaShape::Schema),
    (
        "pattern_properties",
        "patternProperties",
        SubschemaShape::Map,
    ),
    ("dependent_schemas", "dependentSchemas", SubschemaShape::Map),
    (
        "unevaluated_properties",
        "unevaluatedProperties",
        SubschemaShape::Schema,
    ),
    (
        "unevaluated_items",
        "unevaluatedItems",
        SubschemaShape::Schema,
    ),
    ("definitions", "definitions", SubschemaShape::Map),
    ("$defs", "$defs", SubschemaShape::Map),
];

/// Keywords that bound a length or count, as `(canonical, JSON Schema)`.
const COUNT_KEYWORDS: &[(&str, &str)] = &[
    ("min_length", "minLength"),
    ("max_length", "maxLength"),
    ("min_items", "minItems"),
    ("max_items", "maxItems"),
    ("min_properties", "minProperties"),
    ("max_properties", "maxProperties"),
    ("min_contains", "minContains"),
    ("max_contains", "maxContains"),
];

/// Numeric bounds, as `(canonical, JSON Schema, exclusive canonical, exclusive
/// JSON Schema)`.
const BOUND_KEYWORDS: &[(&str, &str, &str, &str)] = &[
    ("min", "minimum", "exclusive_min", "exclusiveMinimum"),
    ("max", "maximum", "exclusive_max", "exclusiveMaximum"),
];

/// Keywords copied through unchanged.
const ANNOTATION_KEYWORDS: &[&str] = &[
    "title",
    "description",
    "format",
    "deprecated",
    "readOnly",
    "writeOnly",
    "example",
    "examples",
    "x-harn-type",
];

/// The value under a keyword's canonical name, else its JSON Schema name.
fn keyword<'a>(
    schema: &'a crate::value::DictMap,
    canonical: &str,
    json: &str,
) -> Option<&'a VmValue> {
    schema.get(canonical).or_else(|| schema.get(json))
}

fn is_finite_schema_number(value: &VmValue) -> bool {
    match value {
        VmValue::Int(_) => true,
        VmValue::Float(value) => value.is_finite(),
        _ => false,
    }
}

pub(super) fn resolve_canonical_ref_with_path(
    root_schema: &crate::value::DictMap,
    pointer: &str,
) -> Option<(String, crate::value::DictMap)> {
    if !pointer.starts_with('#') {
        return None;
    }
    let stripped = pointer.trim_start_matches('#').trim_start_matches('/');
    if stripped.is_empty() {
        return Some(("#".to_string(), root_schema.clone()));
    }

    let mut current = VmValue::dict(root_schema.clone());
    let mut normalized_segments = Vec::new();
    for segment in stripped.split('/') {
        let decoded = segment.replace("~1", "/").replace("~0", "~");
        normalized_segments.push(encode_json_pointer_segment(&decoded));
        current = match current {
            VmValue::Dict(ref map) => map.get(decoded.as_str())?.clone(),
            VmValue::List(ref list) => {
                let idx = decoded.parse::<usize>().ok()?;
                list.get(idx)?.clone()
            }
            _ => return None,
        };
    }
    current
        .as_dict()
        .cloned()
        .map(|schema| (format!("#/{}", normalized_segments.join("/")), schema))
}

fn encode_json_pointer_segment(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

pub(super) fn canonicalize_schema_value(schema: &VmValue) -> Result<VmValue, String> {
    let mut traversal = SchemaTraversal::new();
    let normalized = canonicalize_schema_value_with(schema, &mut traversal)?;
    if traversal.saw_ref() {
        let root = normalized
            .as_dict()
            .ok_or_else(|| "schema must be a dict".to_string())?;
        validate_canonical_ref_graph(root)?;
    }
    Ok(normalized)
}

fn canonicalize_schema_value_with(
    schema: &VmValue,
    traversal: &mut SchemaTraversal,
) -> Result<VmValue, String> {
    with_schema_depth(traversal, |traversal| {
        let schema_dict = schema
            .as_dict()
            .ok_or_else(|| "schema must be a dict".to_string())?;
        Ok(VmValue::dict(canonicalize_schema_dict(
            schema_dict,
            traversal,
        )?))
    })
}

fn canonicalize_schema_dict(
    schema: &crate::value::DictMap,
    traversal: &mut SchemaTraversal,
) -> Result<crate::value::DictMap, String> {
    let mut out = crate::value::DictMap::new();

    for key in ANNOTATION_KEYWORDS {
        if let Some(value) = schema.get(*key) {
            out.insert(crate::value::intern_key(key), value.clone());
        }
    }

    if let Some(reference) = schema.get("$ref") {
        traversal.mark_ref();
        out.insert(crate::value::intern_key("$ref"), reference.clone());
    }

    for (canonical, json, shape) in SUBSCHEMA_KEYWORDS {
        let Some(value) = keyword(schema, canonical, json) else {
            continue;
        };
        let normalized = match (shape, value) {
            // Union spellings are combined below.
            _ if *canonical == "union" => continue,
            (_, VmValue::Nil) => continue,
            (_, VmValue::Bool(_)) if *canonical == "additional_properties" => value.clone(),
            (SubschemaShape::Schema, schema) => canonicalize_subschema(schema, traversal)?,
            (SubschemaShape::List, list) => canonicalize_schema_list(canonical, list, traversal)?,
            (SubschemaShape::Map, VmValue::Dict(schemas)) => {
                VmValue::dict(canonicalize_schema_map(schemas, traversal)?)
            }
            (SubschemaShape::Map, _) => continue,
        };
        out.insert(crate::value::intern_key(canonical), normalized);
    }

    if let Some(required) = schema.get("required") {
        out.insert(
            crate::value::intern_key("required"),
            normalize_string_list(required),
        );
    }

    if let Some(default) = schema.get("default") {
        out.insert(crate::value::intern_key("default"), default.clone());
    }
    if let Some(const_value) = schema.get("const") {
        out.insert(crate::value::intern_key("const"), const_value.clone());
    }
    if let Some(enum_values) = schema.get("enum") {
        out.insert(crate::value::intern_key("enum"), enum_values.clone());
    }

    for (canonical, json, exclusive_canonical, exclusive_json) in BOUND_KEYWORDS {
        let bound = keyword(schema, canonical, json);
        let exclusive = keyword(schema, exclusive_canonical, exclusive_json);
        // OpenAPI 3.0 spells an exclusive bound as a flag beside the bound.
        let (bound, exclusive) = match exclusive {
            Some(VmValue::Bool(true)) => (None, bound),
            Some(VmValue::Bool(false)) => (bound, None),
            exclusive => (bound, exclusive),
        };
        for (key, name, value) in [
            (canonical, json, bound),
            (exclusive_canonical, exclusive_json, exclusive),
        ] {
            let Some(value) = value else { continue };
            if !is_finite_schema_number(value) {
                return Err(format!("{name} must be a finite number"));
            }
            out.insert(crate::value::intern_key(key), value.clone());
        }
    }
    if let Some(multiple_of) = schema
        .get("multiple_of")
        .or_else(|| schema.get("multipleOf"))
    {
        let valid = is_finite_schema_number(multiple_of)
            && match multiple_of {
                VmValue::Int(value) => *value > 0,
                VmValue::Float(value) => *value > 0.0,
                _ => false,
            };
        if !valid {
            return Err("multipleOf must be a finite number greater than zero".to_string());
        }
        out.insert(crate::value::intern_key("multiple_of"), multiple_of.clone());
    }
    for (canonical, json) in COUNT_KEYWORDS {
        if let Some(value) = keyword(schema, canonical, json) {
            out.insert(crate::value::intern_key(canonical), value.clone());
        }
    }
    if let Some(dependencies) = keyword(schema, "dependent_required", "dependentRequired") {
        out.put("dependent_required", dependencies.clone());
    }
    if schema_bool(schema, "unique_items") || schema_bool(schema, "uniqueItems") {
        out.put_bool("unique_items", true);
    }
    if let Some(pattern) = schema.get("pattern") {
        out.insert(crate::value::intern_key("pattern"), pattern.clone());
    }

    if schema_bool(schema, "nullable") {
        out.put_bool("nullable", true);
    }

    if let Some(components) = schema.get("components").and_then(VmValue::as_dict) {
        let mut next_components = components.clone();
        if let Some(schemas) = components.get("schemas").and_then(VmValue::as_dict) {
            next_components.put(
                "schemas",
                VmValue::dict(canonicalize_schema_map(schemas, traversal)?),
            );
        }
        out.put("components", VmValue::dict(next_components));
    }

    let mut unions = Vec::new();
    match schema.get("type") {
        Some(VmValue::String(type_name)) => {
            let normalized_type = normalize_type_name(type_name);
            out.put_str("type", normalized_type.as_str());
        }
        Some(VmValue::List(type_names)) => {
            let branches = type_names
                .iter()
                .map(|item| {
                    let type_name = normalize_type_name(&item.display());
                    VmValue::dict([("type", VmValue::string(type_name))])
                })
                .collect::<Vec<_>>();
            unions.push(VmValue::list(branches));
        }
        _ => {}
    }

    for key in ["union", "oneOf", "anyOf"] {
        if let Some(branches) = schema.get(key) {
            unions.push(canonicalize_schema_list(key, branches, traversal)?);
        }
    }
    // A canonical schema has one union slot, so further unions become
    // conjuncts instead of replacing the first.
    let mut unions = unions.into_iter();
    if let Some(first) = unions.next() {
        out.put("union", first);
    }
    let mut conjuncts = unions
        .map(|branches| VmValue::dict([("union", branches)]))
        .peekable();
    if conjuncts.peek().is_some() {
        let mut all_of = match out.get("all_of") {
            Some(VmValue::List(existing)) => existing.to_vec(),
            _ => Vec::new(),
        };
        all_of.extend(conjuncts);
        out.put("all_of", VmValue::list(all_of));
    }

    if out.get("x-harn-type").map(|v| v.display()) == Some("set".to_string()) {
        out.put_str("type", "set");
    }

    Ok(out)
}

/// Canonicalize a nested schema. JSON Schema also lets one be a boolean: `true`
/// accepts anything and `false` accepts nothing.
fn canonicalize_subschema(
    schema: &VmValue,
    traversal: &mut SchemaTraversal,
) -> Result<VmValue, String> {
    match schema {
        VmValue::Bool(true) => Ok(VmValue::dict(crate::value::DictMap::new())),
        VmValue::Bool(false) => Ok(VmValue::dict([(
            "not",
            VmValue::dict(crate::value::DictMap::new()),
        )])),
        _ => canonicalize_schema_value_with(schema, traversal),
    }
}

fn canonicalize_schema_map(
    source: &crate::value::DictMap,
    traversal: &mut SchemaTraversal,
) -> Result<crate::value::DictMap, String> {
    let mut next = crate::value::DictMap::new();
    for (key, value) in source {
        next.insert(key.clone(), canonicalize_subschema(value, traversal)?);
    }
    Ok(next)
}

fn canonicalize_schema_list(
    name: &str,
    value: &VmValue,
    traversal: &mut SchemaTraversal,
) -> Result<VmValue, String> {
    let list = match value {
        VmValue::List(list) => list,
        _ => return Err(format!("schema {name} must be a list")),
    };
    Ok(VmValue::list(
        list.iter()
            .map(|value| canonicalize_subschema(value, traversal))
            .collect::<Result<Vec<_>, _>>()?,
    ))
}

fn validate_canonical_ref_graph(root_schema: &crate::value::DictMap) -> Result<(), String> {
    let mut traversal = SchemaTraversal::new();
    let mut stack = Vec::new();
    let mut checked = BTreeSet::new();
    validate_ref_graph_dict(
        root_schema,
        root_schema,
        "#",
        &mut traversal,
        &mut stack,
        &mut checked,
    )
}

fn validate_ref_graph_dict(
    schema: &crate::value::DictMap,
    root_schema: &crate::value::DictMap,
    pointer: &str,
    traversal: &mut SchemaTraversal,
    stack: &mut Vec<String>,
    checked: &mut BTreeSet<String>,
) -> Result<(), String> {
    if checked.contains(pointer) {
        return Ok(());
    }
    if let Some(index) = stack.iter().position(|entry| entry == pointer) {
        let mut cycle = stack[index..].to_vec();
        cycle.push(pointer.to_string());
        return Err(format!("cyclic schema reference: {}", cycle.join(" -> ")));
    }

    with_schema_depth(traversal, |traversal| {
        stack.push(pointer.to_string());

        let result =
            validate_ref_graph_dict_inner(schema, root_schema, pointer, traversal, stack, checked);

        stack.pop();
        if result.is_ok() {
            checked.insert(pointer.to_string());
        }
        result
    })
}

fn validate_ref_graph_dict_inner(
    schema: &crate::value::DictMap,
    root_schema: &crate::value::DictMap,
    pointer: &str,
    traversal: &mut SchemaTraversal,
    stack: &mut Vec<String>,
    checked: &mut BTreeSet<String>,
) -> Result<(), String> {
    if let Some(VmValue::String(reference)) = schema.get("$ref") {
        traversal.expand_ref()?;
        if let Some((target_pointer, target_schema)) =
            resolve_canonical_ref_with_path(root_schema, reference)
        {
            validate_ref_graph_dict(
                &target_schema,
                root_schema,
                &target_pointer,
                traversal,
                stack,
                checked,
            )?;
        }
    }

    for (keyword, _, shape) in SUBSCHEMA_KEYWORDS {
        let children: Vec<(String, &VmValue)> = match schema.get(*keyword) {
            Some(VmValue::List(branches)) => branches
                .iter()
                .enumerate()
                .map(|(index, child)| (format!("{pointer}/{keyword}/{index}"), child))
                .collect(),
            Some(VmValue::Dict(children)) if *shape == SubschemaShape::Map => children
                .iter()
                .map(|(name, child)| {
                    let name = encode_json_pointer_segment(name);
                    (format!("{pointer}/{keyword}/{name}"), child)
                })
                .collect(),
            Some(child) => vec![(format!("{pointer}/{keyword}"), child)],
            None => continue,
        };
        for (pointer, child) in children {
            validate_ref_graph_value(child, root_schema, &pointer, traversal, stack, checked)?;
        }
    }
    if let Some(schemas) = schema
        .get("components")
        .and_then(VmValue::as_dict)
        .and_then(|components| components.get("schemas"))
        .and_then(VmValue::as_dict)
    {
        for (name, child) in schemas.iter() {
            validate_ref_graph_value(
                child,
                root_schema,
                &format!(
                    "{pointer}/components/schemas/{}",
                    encode_json_pointer_segment(name)
                ),
                traversal,
                stack,
                checked,
            )?;
        }
    }
    Ok(())
}

fn validate_ref_graph_value(
    value: &VmValue,
    root_schema: &crate::value::DictMap,
    pointer: &str,
    traversal: &mut SchemaTraversal,
    stack: &mut Vec<String>,
    checked: &mut BTreeSet<String>,
) -> Result<(), String> {
    let Some(schema) = value.as_dict() else {
        return Ok(());
    };
    validate_ref_graph_dict(schema, root_schema, pointer, traversal, stack, checked)
}

fn normalize_string_list(value: &VmValue) -> VmValue {
    match value {
        VmValue::List(items) => VmValue::strings(items.iter().map(|item| item.display())),
        _ => VmValue::list(Vec::new()),
    }
}

fn normalize_type_name(type_name: &str) -> String {
    match type_name {
        "object" => "dict".to_string(),
        "array" => "list".to_string(),
        "integer" => "int".to_string(),
        "number" => "float".to_string(),
        "boolean" => "bool".to_string(),
        "null" => "nil".to_string(),
        other => other.to_string(),
    }
}

pub(super) fn canonical_to_json_schema(
    schema: &VmValue,
    openapi_style: bool,
) -> Result<serde_json::Value, String> {
    let mut traversal = SchemaTraversal::new();
    canonical_to_json_schema_with(schema, openapi_style, &mut traversal)
}

fn canonical_to_json_schema_with(
    schema: &VmValue,
    openapi_style: bool,
    traversal: &mut SchemaTraversal,
) -> Result<serde_json::Value, String> {
    with_schema_depth(traversal, |traversal| {
        let schema_dict = match schema {
            VmValue::Dict(dict) => dict,
            VmValue::Bool(value) => return Ok(serde_json::Value::Bool(*value)),
            _ => return Ok(serde_json::json!({})),
        };
        let mut out = serde_json::Map::new();

        if let Some(reference) = schema_dict.get("$ref").and_then(|value| match value {
            VmValue::String(value) => Some(value.to_string()),
            _ => None,
        }) {
            out.insert("$ref".to_string(), serde_json::Value::String(reference));
        }

        if let Some(type_name) = schema_type_name(schema_dict) {
            match type_name {
                "bytes" => {
                    out.extend(crate::value::json::bytes_json_schema(openapi_style));
                }
                "set" => {
                    out.insert(
                        "type".to_string(),
                        serde_json::Value::String("array".into()),
                    );
                    out.insert("uniqueItems".to_string(), serde_json::Value::Bool(true));
                    out.insert(
                        "x-harn-type".to_string(),
                        serde_json::Value::String("set".into()),
                    );
                }
                "any" => {}
                "closure" => {
                    out.insert(
                        "type".to_string(),
                        serde_json::Value::String("string".into()),
                    );
                    out.insert(
                        "x-harn-type".to_string(),
                        serde_json::Value::String("closure".into()),
                    );
                }
                "builtin" => {
                    out.insert(
                        "type".to_string(),
                        serde_json::Value::String("string".into()),
                    );
                    out.insert(
                        "x-harn-type".to_string(),
                        serde_json::Value::String("builtin".into()),
                    );
                }
                other => {
                    out.insert("type".to_string(), json_type_for_harn(other));
                }
            }
        }

        for (canonical, json, exclusive_canonical, exclusive_json) in BOUND_KEYWORDS {
            let bound = schema_number(schema_dict, canonical);
            let exclusive = schema_number(schema_dict, exclusive_canonical);
            if !openapi_style {
                out.extend(bound.map(|bound| (json.to_string(), bound.into())));
                out.extend(exclusive.map(|bound| (exclusive_json.to_string(), bound.into())));
                continue;
            }
            // OpenAPI 3.0 holds one bound and a flag, so export the tighter.
            let exclusive = exclusive.filter(|exclusive| {
                let Some(bound) = bound.as_ref().and_then(serde_json::Number::as_f64) else {
                    return true;
                };
                exclusive.as_f64().is_some_and(|exclusive| {
                    if *canonical == "min" {
                        exclusive >= bound
                    } else {
                        exclusive <= bound
                    }
                })
            });
            if exclusive.is_some() {
                out.insert(exclusive_json.to_string(), serde_json::Value::Bool(true));
            }
            out.extend(
                exclusive
                    .or(bound)
                    .map(|bound| (json.to_string(), bound.into())),
            );
        }
        if let Some(multiple_of) = schema_number(schema_dict, "multiple_of") {
            out.insert(
                "multipleOf".to_string(),
                serde_json::Value::Number(multiple_of),
            );
        }
        for (canonical, json) in COUNT_KEYWORDS {
            if let Some(count) = schema_number(schema_dict, canonical) {
                out.insert(json.to_string(), serde_json::Value::Number(count));
            }
        }
        if let Some(dependencies) = schema_dict.get("dependent_required") {
            out.insert(
                "dependentRequired".to_string(),
                vm_value_to_serde_json(dependencies),
            );
        }
        if schema_bool(schema_dict, "unique_items") {
            out.insert("uniqueItems".to_string(), serde_json::Value::Bool(true));
        }
        if let Some(VmValue::String(pattern)) = schema_dict.get("pattern") {
            out.insert(
                "pattern".to_string(),
                serde_json::Value::String(pattern.to_string()),
            );
        }
        if let Some(default) = schema_dict.get("default") {
            out.insert("default".to_string(), vm_value_to_serde_json(default));
        }
        if let Some(const_value) = schema_dict.get("const") {
            out.insert("const".to_string(), vm_value_to_serde_json(const_value));
        }
        if let Some(VmValue::List(enum_values)) = schema_dict.get("enum") {
            out.insert(
                "enum".to_string(),
                serde_json::Value::Array(enum_values.iter().map(vm_value_to_serde_json).collect()),
            );
        }
        for (canonical, json, shape) in SUBSCHEMA_KEYWORDS {
            // Definitions stay out of the nullable rewrite below, and a union
            // may collapse to OpenAPI's `nullable`.
            if matches!(*canonical, "union" | "definitions" | "$defs") {
                continue;
            }
            if let Some(value) = schema_dict.get(*canonical) {
                out.insert(
                    json.to_string(),
                    export_subschemas(value, *shape, openapi_style, traversal)?,
                );
            }
        }
        if let Some(VmValue::List(required)) = schema_dict.get("required") {
            out.insert(
                "required".to_string(),
                serde_json::Value::Array(
                    required
                        .iter()
                        .map(|value| serde_json::Value::String(value.display()))
                        .collect(),
                ),
            );
        } else if !openapi_style && out.contains_key("properties") {
            out.entry("required".to_string())
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
        }
        if let Some(VmValue::List(union_schemas)) = schema_dict.get("union") {
            let branches = union_schemas
                .iter()
                .map(|value| canonical_to_json_schema_with(value, openapi_style, traversal))
                .collect::<Result<Vec<_>, _>>()?;
            let null_index = branches
                .iter()
                .position(json_schema_is_null_type)
                .filter(|_| openapi_style && branches.len() == 2);
            let collapsed = null_index.and_then(|null_index| {
                branches[1 - null_index]
                    .as_object()
                    .filter(|branch| branch.keys().all(|key| !out.contains_key(key)))
                    .cloned()
            });
            if let Some(branch) = collapsed {
                out.extend(branch);
                out.insert("nullable".to_string(), serde_json::Value::Bool(true));
            } else {
                // Canonical Harn unions have inclusive "matches any branch"
                // semantics, including when the input used JSON Schema's `oneOf`
                // spelling. Export them as `anyOf` so overlapping branches remain
                // valid instead of acquiring an exclusivity constraint.
                out.insert("anyOf".to_string(), serde_json::Value::Array(branches));
            }
        }

        if schema_bool(schema_dict, "nullable") {
            if openapi_style {
                out.insert("nullable".to_string(), serde_json::Value::Bool(true));
            } else {
                if let Some(existing) = out.remove("type") {
                    out.insert(
                        "type".to_string(),
                        serde_json::Value::Array(vec![
                            existing,
                            serde_json::Value::String("null".into()),
                        ]),
                    );
                }
                // Unlike type-specific constraints, these keywords can reject
                // null independently of `type`. Keep root definitions and
                // properties anchored while widening their conjunction.
                let mut constraints = serde_json::Map::new();
                for key in [
                    "$ref", "enum", "const", "allOf", "anyOf", "not", "if", "then", "else",
                ] {
                    if let Some(value) = out.remove(key) {
                        constraints.insert(key.to_string(), value);
                    }
                }
                if !constraints.is_empty() {
                    out.insert(
                        "anyOf".to_string(),
                        serde_json::json!([
                            {"type": "null"},
                            serde_json::Value::Object(constraints),
                        ]),
                    );
                }
            }
        }

        for key in ["definitions", "$defs"] {
            if let Some(definitions) = schema_dict.get(key) {
                out.insert(
                    key.to_string(),
                    export_subschemas(definitions, SubschemaShape::Map, openapi_style, traversal)?,
                );
            }
        }
        if let Some(VmValue::Dict(components)) = schema_dict.get("components") {
            let mut next_components = serde_json::Map::new();
            for (key, value) in components.iter() {
                if key.as_str() == "schemas" {
                    let schemas = value
                        .as_dict()
                        .map(|schemas| export_schema_map(schemas, openapi_style, traversal))
                        .transpose()?
                        .unwrap_or_default();
                    next_components.insert("schemas".to_string(), schemas.into());
                } else {
                    next_components.insert(key.to_string(), vm_value_to_serde_json(value));
                }
            }
            out.insert(
                "components".to_string(),
                serde_json::Value::Object(next_components),
            );
        }

        for key in ANNOTATION_KEYWORDS {
            if let Some(value) = schema_dict.get(*key) {
                out.insert(key.to_string(), vm_value_to_serde_json(value));
            }
        }

        Ok(serde_json::Value::Object(out))
    })
}

/// Export the schema, schema map, or schema list under a canonical keyword.
fn export_subschemas(
    value: &VmValue,
    shape: SubschemaShape,
    openapi_style: bool,
    traversal: &mut SchemaTraversal,
) -> Result<serde_json::Value, String> {
    match value {
        VmValue::List(schemas) => schemas
            .iter()
            .map(|schema| canonical_to_json_schema_with(schema, openapi_style, traversal))
            .collect::<Result<Vec<_>, _>>()
            .map(serde_json::Value::Array),
        VmValue::Dict(schemas) if shape == SubschemaShape::Map => {
            export_schema_map(schemas, openapi_style, traversal).map(serde_json::Value::Object)
        }
        schema => canonical_to_json_schema_with(schema, openapi_style, traversal),
    }
}

fn export_schema_map(
    schemas: &crate::value::DictMap,
    openapi_style: bool,
    traversal: &mut SchemaTraversal,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    schemas
        .iter()
        .map(|(name, schema)| {
            canonical_to_json_schema_with(schema, openapi_style, traversal)
                .map(|schema| (name.to_string(), schema))
        })
        .collect()
}

fn json_schema_is_null_type(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .and_then(|object| object.get("type"))
        .and_then(serde_json::Value::as_str)
        == Some("null")
}

fn json_type_for_harn(type_name: &str) -> serde_json::Value {
    let json_type = match type_name {
        "int" => "integer",
        "float" => "number",
        "bool" => "boolean",
        "list" => "array",
        "dict" => "object",
        "nil" => "null",
        other => other,
    };
    serde_json::Value::String(json_type.to_string())
}
