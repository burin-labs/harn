use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use crate::value::{StructLayout, VmValue};

use super::canonicalize::{
    canonical_to_json_schema, resolve_canonical_ref_with_path, SubschemaShape, SUBSCHEMA_KEYWORDS,
};
use super::limits::{with_child_ref_budget, SchemaTraversal};
use super::result::{ValidationIssue, ValidationResult};
use super::type_check::{actual_value_type, schema_type_name, value_matches_type};
use super::validate::ValidationOptions;
use super::{child_path, index_path, vm_value_to_serde_json};

const MAX_CACHED_SCHEMA_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InputRepresentation {
    Native,
    Json,
}

#[derive(Clone, Copy)]
struct NormalizationOptions {
    apply_defaults: bool,
    representation: InputRepresentation,
}

#[derive(Clone)]
enum CompiledValidator {
    Ready(Arc<jsonschema::Validator>),
    Invalid(Arc<str>),
}

fn validator_cache() -> &'static quick_cache::sync::Cache<String, CompiledValidator> {
    static CACHE: OnceLock<quick_cache::sync::Cache<String, CompiledValidator>> = OnceLock::new();
    CACHE.get_or_init(|| {
        quick_cache::sync::Cache::new(
            crate::runtime_limits::RuntimeLimits::DEFAULT.max_schema_validator_cache_entries,
        )
    })
}

fn compile_validator(schema: &serde_json::Value) -> CompiledValidator {
    if !schema_is_cacheable(schema) {
        return build_validator(schema);
    }
    let serialized = crate::canonical_json::to_vec(schema);
    if serialized.len() > MAX_CACHED_SCHEMA_BYTES {
        return build_validator(schema);
    }
    let cache_key = blake3::hash(&serialized).to_hex().to_string();
    if let Some(validator) = validator_cache().get(&cache_key) {
        return validator;
    }
    let validator = build_validator(schema);
    validator_cache().insert(cache_key, validator.clone());
    validator
}

fn build_validator(schema: &serde_json::Value) -> CompiledValidator {
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .with_keyword(INTEGER_MULTIPLE_OF, |_, divisor, _| {
            divisor
                .as_i64()
                .map(|divisor| Box::new(IntegerMultipleOf(divisor)) as _)
                .ok_or_else(|| jsonschema::ValidationError::schema("expected an integer"))
        })
        .build(schema);
    match validator {
        Ok(validator) => CompiledValidator::Ready(Arc::new(validator)),
        Err(error) => CompiledValidator::Invalid(Arc::from(error.to_string())),
    }
}

fn schema_is_cacheable(schema: &serde_json::Value) -> bool {
    // A compiled validator owns literal constraint and annotation values. Do
    // not extend the lifetime of caller data that could contain a secret.
    let mut pending = vec![schema];
    while let Some(value) = pending.pop() {
        match value {
            serde_json::Value::Object(object) => {
                if object.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        "const" | "enum" | "default" | "example" | "examples"
                    )
                }) {
                    return false;
                }
                pending.extend(object.values());
            }
            serde_json::Value::Array(items) => pending.extend(items),
            _ => {}
        }
    }
    true
}

pub(super) fn validate_schema_value(
    data: &VmValue,
    schema: &VmValue,
    options: ValidationOptions,
) -> ValidationResult {
    validate_schema_value_as(data, schema, options, InputRepresentation::Native)
}

pub(super) fn validate_schema_value_as(
    data: &VmValue,
    schema: &VmValue,
    options: ValidationOptions,
    representation: InputRepresentation,
) -> ValidationResult {
    let root = schema.as_dict().cloned().unwrap_or_default();
    let mut traversal = SchemaTraversal::new();
    let normalized = if options.apply_defaults || representation == InputRepresentation::Json {
        normalize_input(
            data,
            &root,
            &root,
            &mut traversal,
            NormalizationOptions {
                apply_defaults: options.apply_defaults,
                representation,
            },
        )
    } else {
        data.clone()
    };

    let mut traversal = SchemaTraversal::new();
    let mut ref_stack = Vec::new();
    let mut errors = Vec::new();
    validate_harn_types(
        &normalized,
        &root,
        &root,
        "",
        &mut traversal,
        &mut ref_stack,
        &mut errors,
    );
    if errors.is_empty() {
        errors.extend(validate_json_schema(&normalized, schema));
    }
    ValidationResult {
        value: normalized,
        errors,
    }
}

pub(super) fn validate_schema_fragment(
    value: &VmValue,
    schema: &crate::value::DictMap,
    root: &crate::value::DictMap,
    path: &str,
    _options: ValidationOptions,
) -> ValidationResult {
    let mut traversal = SchemaTraversal::new();
    let mut ref_stack = Vec::new();
    let mut errors = Vec::new();
    validate_harn_types(
        value,
        schema,
        root,
        path,
        &mut traversal,
        &mut ref_stack,
        &mut errors,
    );
    if errors.is_empty() {
        let fragment = VmValue::dict(schema.clone());
        let root = VmValue::dict(root.clone());
        errors.extend(validate_json_schema_fragment(value, &fragment, &root, path));
    }
    ValidationResult {
        value: value.clone(),
        errors,
    }
}

fn validate_json_schema_fragment(
    value: &VmValue,
    schema: &VmValue,
    root: &VmValue,
    path_prefix: &str,
) -> Vec<ValidationIssue> {
    let mut json_schema = match canonical_to_json_schema(schema, false) {
        Ok(schema) => schema,
        Err(error) => return vec![ValidationIssue::schema(path_prefix, error)],
    };
    if let (Some(fragment), Ok(serde_json::Value::Object(root))) = (
        json_schema.as_object_mut(),
        canonical_to_json_schema(root, false),
    ) {
        for key in ["definitions", "$defs", "components"] {
            if let Some(value) = root.get(key) {
                fragment
                    .entry(key.to_string())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    validate_exported_json_schema(value, json_schema, path_prefix)
}

fn validate_json_schema(value: &VmValue, schema: &VmValue) -> Vec<ValidationIssue> {
    let json_schema = match canonical_to_json_schema(schema, false) {
        Ok(schema) => schema,
        Err(error) => return vec![ValidationIssue::schema("", error)],
    };
    validate_exported_json_schema(value, json_schema, "")
}

fn validate_exported_json_schema(
    value: &VmValue,
    mut json_schema: serde_json::Value,
    path_prefix: &str,
) -> Vec<ValidationIssue> {
    let depth_limit = crate::runtime_limits::RuntimeLimits::DEFAULT.max_value_depth;
    if !crate::value::recursion::depth_within(value, depth_limit) {
        return vec![ValidationIssue::schema(
            path_prefix,
            format!("value nesting exceeds the maximum validation depth ({depth_limit})"),
        )];
    }
    if let Err(error) =
        reject_unchecked_harn_types(&json_schema, &json_schema, None, &mut BTreeSet::new())
    {
        return vec![ValidationIssue::schema(path_prefix, error)];
    }
    prepare_for_validator(&mut json_schema);
    let validator = match compile_validator(&json_schema) {
        CompiledValidator::Ready(validator) => validator,
        CompiledValidator::Invalid(error) => {
            return vec![ValidationIssue::schema(
                path_prefix,
                format!("invalid JSON Schema: {error}"),
            )]
        }
    };
    let instance = vm_value_to_serde_json(value);
    validator
        .iter_errors(&instance)
        .map(|error| {
            let suffix = json_pointer_to_harn_path(&error.instance_path().to_string(), &instance);
            let path = if suffix.is_empty() {
                path_prefix.to_string()
            } else if suffix.starts_with('[') && !path_prefix.is_empty() {
                format!("{path_prefix}{suffix}")
            } else {
                child_path(path_prefix, &suffix)
            };
            let message = error.to_string().replace(INTEGER_MULTIPLE_OF, "multipleOf");
            ValidationIssue::json_schema(&path, error.kind().keyword(), message)
        })
        .collect()
}

/// `jsonschema` represents `multipleOf` divisors as `f64` unless its
/// `arbitrary-precision` feature is enabled. That feature also enables
/// serde_json's process-wide arbitrary number representation, which changes
/// ordinary typed serde round trips. Integer divisors therefore move to this
/// keyword, which checks integers with exact i64 arithmetic.
const INTEGER_MULTIPLE_OF: &str = "x-harn-integer-multiple-of";

struct IntegerMultipleOf(i64);

impl<'i> jsonschema::Keyword<'i> for IntegerMultipleOf {
    fn validate(
        &self,
        instance: &'i serde_json::Value,
    ) -> Result<(), jsonschema::ValidationError<'i>> {
        if self.is_valid(instance) {
            return Ok(());
        }
        Err(jsonschema::ValidationError::custom(format!(
            "{instance} is not a multiple of {}",
            self.0
        )))
    }

    fn is_valid(&self, instance: &'i serde_json::Value) -> bool {
        match (instance.as_i64(), instance.as_f64()) {
            (Some(value), _) => self.0 > 0 && value % self.0 == 0,
            (None, Some(value)) => integral_float_is_multiple_of(value, self.0),
            (None, None) => true,
        }
    }
}

fn integral_float_is_multiple_of(value: f64, divisor: i64) -> bool {
    if divisor <= 0 || !value.is_finite() || value.fract() != 0.0 {
        return false;
    }
    if value == 0.0 {
        return true;
    }

    const FRACTION_BITS: u32 = 52;
    const EXPONENT_BIAS: i32 = 1023;
    const FRACTION_MASK: u64 = (1_u64 << FRACTION_BITS) - 1;

    let bits = value.to_bits();
    let raw_exponent = ((bits >> FRACTION_BITS) & 0x7ff) as i32;
    let fraction = bits & FRACTION_MASK;
    let (significand, binary_exponent) = if raw_exponent == 0 {
        (fraction, 1 - EXPONENT_BIAS - FRACTION_BITS as i32)
    } else {
        (
            fraction | (1_u64 << FRACTION_BITS),
            raw_exponent - EXPONENT_BIAS - FRACTION_BITS as i32,
        )
    };
    let modulus = divisor as u128;

    if binary_exponent >= 0 {
        let remainder = u128::from(significand) % modulus;
        let scale = power_of_two_mod(binary_exponent as u32, modulus);
        (remainder * scale).is_multiple_of(modulus)
    } else {
        let shift = (-binary_exponent) as u32;
        // A non-zero integral f64 cannot need more bits removed than its
        // significand contains. Keep the guard explicit so the shift remains
        // total even if this helper is later called before the integrality check.
        shift < u64::BITS && u128::from(significand >> shift).is_multiple_of(modulus)
    }
}

fn power_of_two_mod(mut exponent: u32, modulus: u128) -> u128 {
    let mut result = 1 % modulus;
    let mut base = 2 % modulus;
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = (result * base) % modulus;
        }
        base = (base * base) % modulus;
        exponent >>= 1;
    }
    result
}

fn is_json_type(kind: &serde_json::Value) -> bool {
    matches!(
        kind.as_str(),
        Some("array" | "boolean" | "integer" | "null" | "number" | "object" | "string")
    )
}

/// Refuse a Harn-only type where only the generic validator looks. It sees the
/// JSON form of a value, so it cannot tell a decimal from a string, and
/// dropping the type would turn `not: {type: "decimal"}` into "never".
/// `keyword` names the enclosing keyword that `validate_harn_types` skips.
fn reject_unchecked_harn_types<'a>(
    schema: &'a serde_json::Value,
    root: &'a serde_json::Value,
    keyword: Option<&str>,
    seen_refs: &mut BTreeSet<&'a str>,
) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return Ok(());
    };
    if let Some(keyword) = keyword {
        // Tagged bytes keep a distinct JSON form; the other annotated types
        // are exported under an ordinary JSON type.
        let annotated = object.get("x-harn-type").filter(|kind| *kind != "bytes");
        let declared = match object.get("type") {
            Some(serde_json::Value::Array(kinds)) => kinds.as_slice(),
            Some(kind) => std::slice::from_ref(kind),
            None => &[],
        };
        let unchecked = annotated
            .into_iter()
            .chain(declared.iter().filter(|kind| !is_json_type(kind)))
            .filter_map(serde_json::Value::as_str)
            .find(|kind| *kind != "any");
        if let Some(kind) = unchecked {
            return Err(format!("{keyword} cannot test the Harn type '{kind}'"));
        }
        if let Some(pointer) = object.get("$ref").and_then(serde_json::Value::as_str) {
            if seen_refs.insert(pointer) {
                if let Some(target) = root.pointer(pointer.trim_start_matches('#')) {
                    reject_unchecked_harn_types(target, root, Some(keyword), seen_refs)?;
                }
            }
        }
    }
    for (_, name, shape) in SUBSCHEMA_KEYWORDS {
        let Some(nested) = object.get(*name) else {
            continue;
        };
        let keyword = keyword.or(match *name {
            "properties" | "items" | "prefixItems" | "anyOf" | "allOf" | "$defs"
            | "definitions" => None,
            "additionalProperties" if !object.contains_key("patternProperties") => None,
            name => Some(name),
        });
        match (nested, shape) {
            (serde_json::Value::Array(schemas), _) => schemas.iter().try_for_each(|schema| {
                reject_unchecked_harn_types(schema, root, keyword, seen_refs)
            })?,
            (serde_json::Value::Object(schemas), SubschemaShape::Map) => {
                schemas.values().try_for_each(|schema| {
                    reject_unchecked_harn_types(schema, root, keyword, seen_refs)
                })?;
            }
            (schema, _) => reject_unchecked_harn_types(schema, root, keyword, seen_refs)?,
        }
    }
    Ok(())
}

/// Rewrite each schema for the generic validator: drop Harn-only type names,
/// which `validate_harn_types` checks, and route integer divisors to
/// [`INTEGER_MULTIPLE_OF`]. Literal data under `const` or `enum` is untouched.
fn prepare_for_validator(schema: &mut serde_json::Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    // Preserve `"integer"`: the unified numeric rule rejects floats for int, so
    // exported schemas must advertise integer (harn#6267).
    let types_are_json = match object.get("type") {
        Some(serde_json::Value::Array(kinds)) => kinds.iter().all(is_json_type),
        Some(kind) => is_json_type(kind),
        None => true,
    };
    if !types_are_json {
        object.remove("type");
    }
    if object.get("multipleOf").is_some_and(|value| value.is_i64()) {
        if let Some(divisor) = object.remove("multipleOf") {
            object.insert(INTEGER_MULTIPLE_OF.to_string(), divisor);
        }
    }
    for (_, keyword, shape) in SUBSCHEMA_KEYWORDS {
        match (object.get_mut(*keyword), shape) {
            (Some(serde_json::Value::Array(schemas)), _) => {
                schemas.iter_mut().for_each(prepare_for_validator);
            }
            (Some(serde_json::Value::Object(schemas)), SubschemaShape::Map) => {
                schemas.values_mut().for_each(prepare_for_validator);
            }
            (Some(schema), _) => prepare_for_validator(schema),
            (None, _) => {}
        }
    }
    if let Some(schemas) = object
        .get_mut("components")
        .and_then(|components| components.get_mut("schemas"))
        .and_then(serde_json::Value::as_object_mut)
    {
        schemas.values_mut().for_each(prepare_for_validator);
    }
}

fn json_pointer_to_harn_path(pointer: &str, instance: &serde_json::Value) -> String {
    let mut path = String::new();
    let mut current = Some(instance);
    for raw in pointer.split('/').skip(1) {
        let segment = raw.replace("~1", "/").replace("~0", "~");
        if let Some(serde_json::Value::Array(items)) = current {
            path.push('[');
            path.push_str(&segment);
            path.push(']');
            current = segment
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get(index));
        } else if path.is_empty() {
            path.push_str(&segment);
            current = current
                .and_then(serde_json::Value::as_object)
                .and_then(|object| object.get(&segment));
        } else {
            path.push('.');
            path.push_str(&segment);
            current = current
                .and_then(serde_json::Value::as_object)
                .and_then(|object| object.get(&segment));
        }
    }
    path
}

#[allow(clippy::too_many_arguments)]
fn validate_harn_types(
    value: &VmValue,
    schema: &crate::value::DictMap,
    root: &crate::value::DictMap,
    path: &str,
    traversal: &mut SchemaTraversal,
    ref_stack: &mut Vec<String>,
    errors: &mut Vec<ValidationIssue>,
) {
    if let Err(error) = traversal.enter_schema() {
        errors.push(ValidationIssue::schema(path, error));
        return;
    }
    validate_harn_types_inner(value, schema, root, path, traversal, ref_stack, errors);
    traversal.exit_schema();
}

#[allow(clippy::too_many_arguments)]
fn validate_harn_types_inner(
    value: &VmValue,
    schema: &crate::value::DictMap,
    root: &crate::value::DictMap,
    path: &str,
    traversal: &mut SchemaTraversal,
    ref_stack: &mut Vec<String>,
    errors: &mut Vec<ValidationIssue>,
) {
    if matches!(value, VmValue::Nil) && super::schema_bool(schema, "nullable") {
        return;
    }
    if let Some(VmValue::String(pointer)) = schema.get("$ref") {
        if let Err(error) = traversal.expand_ref() {
            errors.push(ValidationIssue::schema(path, error));
            return;
        }
        let Some((resolved_pointer, resolved)) = resolve_canonical_ref_with_path(root, pointer)
        else {
            errors.push(ValidationIssue::schema(
                path,
                format!("unresolved schema reference '{pointer}'"),
            ));
            return;
        };
        if let Some(index) = ref_stack
            .iter()
            .position(|entry| entry == &resolved_pointer)
        {
            let mut cycle = ref_stack[index..].to_vec();
            cycle.push(resolved_pointer);
            errors.push(ValidationIssue::schema(
                path,
                format!("cyclic schema reference: {}", cycle.join(" -> ")),
            ));
            return;
        }
        ref_stack.push(resolved_pointer);
        validate_harn_types(value, &resolved, root, path, traversal, ref_stack, errors);
        ref_stack.pop();
        return;
    }
    if let Some(VmValue::List(branches)) = schema.get("union") {
        let matched = branches.iter().filter_map(VmValue::as_dict).any(|branch| {
            let mut branch_errors = Vec::new();
            validate_harn_types(
                value,
                branch,
                root,
                path,
                traversal,
                ref_stack,
                &mut branch_errors,
            );
            branch_errors.is_empty()
        });
        if !matched {
            errors.push(ValidationIssue::schema(
                path,
                "value did not match any union branch",
            ));
            return;
        }
    }
    if let Some(VmValue::List(branches)) = schema.get("all_of") {
        for branch in branches.iter().filter_map(VmValue::as_dict) {
            validate_harn_types(value, branch, root, path, traversal, ref_stack, errors);
        }
    }
    if let Some(expected) = schema_type_name(schema) {
        if !value_matches_type(value, expected) {
            errors.push(ValidationIssue::wrong_type(
                path,
                format!(
                    "expected type '{}', got '{}'",
                    expected,
                    actual_value_type(value)
                ),
            ));
            return;
        }
    }
    let fields = match value {
        VmValue::Dict(fields) => Some(fields.as_ref()),
        VmValue::StructInstance(_) => None,
        _ => None,
    };
    let struct_fields = value.struct_fields_map();
    if let Some(fields) = fields.or(struct_fields.as_ref()) {
        let mut known = BTreeSet::new();
        if let Some(VmValue::Dict(properties)) = schema.get("properties") {
            for (name, child_schema) in properties.iter() {
                known.insert(name.clone());
                if let (Some(child), Some(child_schema)) =
                    (fields.get(name), child_schema.as_dict())
                {
                    with_child_ref_budget(traversal, |traversal| {
                        validate_harn_types(
                            child,
                            child_schema,
                            root,
                            &child_path(path, name),
                            traversal,
                            ref_stack,
                            errors,
                        );
                    });
                }
            }
        }
        if let Some(extra_schema) = additional_schema(schema) {
            for (name, child) in fields.iter().filter(|(name, _)| !known.contains(*name)) {
                with_child_ref_budget(traversal, |traversal| {
                    validate_harn_types(
                        child,
                        extra_schema,
                        root,
                        &child_path(path, name),
                        traversal,
                        ref_stack,
                        errors,
                    );
                });
            }
        }
    } else if let Some(items) = collection_items(value) {
        for (index, child) in items.iter().enumerate() {
            let Some(item_schema) = item_schema(schema, index) else {
                continue;
            };
            with_child_ref_budget(traversal, |traversal| {
                validate_harn_types(
                    child,
                    item_schema,
                    root,
                    &index_path(path, index),
                    traversal,
                    ref_stack,
                    errors,
                );
            });
        }
    }
}

/// The schema for properties `properties` does not name. Once
/// `pattern_properties` may also claim a name, only the generic validator
/// decides which schema applies.
fn additional_schema(schema: &crate::value::DictMap) -> Option<&crate::value::DictMap> {
    if schema.contains_key("pattern_properties") {
        return None;
    }
    schema.get("additional_properties")?.as_dict()
}

/// The schema for the element at `index`: `items` covers what `prefix_items`
/// does not.
fn item_schema(schema: &crate::value::DictMap, index: usize) -> Option<&crate::value::DictMap> {
    let prefix = match schema.get("prefix_items") {
        Some(VmValue::List(prefix)) => prefix.get(index),
        _ => None,
    };
    prefix.or_else(|| schema.get("items"))?.as_dict()
}

fn collection_items(value: &VmValue) -> Option<&[VmValue]> {
    match value {
        VmValue::List(items) => Some(items),
        VmValue::Set(items) => Some(items.items()),
        _ => None,
    }
}

fn normalize_input(
    value: &VmValue,
    schema: &crate::value::DictMap,
    root: &crate::value::DictMap,
    traversal: &mut SchemaTraversal,
    options: NormalizationOptions,
) -> VmValue {
    if traversal.enter_schema().is_err() {
        return value.clone();
    }
    let normalized = normalize_input_inner(value, schema, root, traversal, options);
    traversal.exit_schema();
    normalized
}

fn normalize_input_inner(
    value: &VmValue,
    schema: &crate::value::DictMap,
    root: &crate::value::DictMap,
    traversal: &mut SchemaTraversal,
    options: NormalizationOptions,
) -> VmValue {
    if let Some(VmValue::String(pointer)) = schema.get("$ref") {
        if traversal.expand_ref().is_err() {
            return value.clone();
        }
        return resolve_canonical_ref_with_path(root, pointer).map_or_else(
            || value.clone(),
            |(_, resolved)| normalize_input(value, &resolved, root, traversal, options),
        );
    }
    if options.representation == InputRepresentation::Json
        && schema_type_name(schema) == Some("bytes")
    {
        return crate::value::json::decode_tagged_bytes(value).unwrap_or_else(|| value.clone());
    }
    let mut normalized = value.clone();
    if let Some(VmValue::List(branches)) = schema.get("all_of") {
        for branch in branches.iter().filter_map(VmValue::as_dict) {
            normalized = normalize_input(&normalized, branch, root, traversal, options);
        }
    }
    if let Some(VmValue::List(branches)) = schema.get("union") {
        for branch in branches.iter().filter_map(VmValue::as_dict) {
            let candidate = normalize_input(&normalized, branch, root, traversal, options);
            let result = validate_schema_fragment(
                &candidate,
                branch,
                root,
                "",
                ValidationOptions {
                    apply_defaults: false,
                },
            );
            if result.errors.is_empty() {
                normalized = candidate;
                break;
            }
        }
    }

    let original_layout = match &normalized {
        VmValue::StructInstance(instance) => Some(instance.layout.clone()),
        _ => None,
    };
    if let Some(mut fields) = normalized
        .struct_fields_map()
        .or_else(|| normalized.as_dict().map(|fields| fields.as_ref().clone()))
    {
        if let Some(VmValue::Dict(properties)) = schema.get("properties") {
            for (name, child_schema) in properties.iter() {
                let Some(child_schema) = child_schema.as_dict() else {
                    continue;
                };
                if let Some(child) = fields.get(name).cloned() {
                    let normalized = with_child_ref_budget(traversal, |traversal| {
                        normalize_input(&child, child_schema, root, traversal, options)
                    });
                    fields.insert(name.clone(), normalized);
                } else if let Some(default) = child_schema
                    .get("default")
                    .filter(|_| options.apply_defaults)
                {
                    let normalized = with_child_ref_budget(traversal, |traversal| {
                        normalize_input(default, child_schema, root, traversal, options)
                    });
                    fields.insert(name.clone(), normalized);
                }
            }
        }
        if options.representation == InputRepresentation::Json {
            if let Some(additional) = additional_schema(schema) {
                let properties = schema.get("properties").and_then(VmValue::as_dict);
                let additional_options = NormalizationOptions {
                    apply_defaults: false,
                    ..options
                };
                for (name, child) in fields.clone().iter() {
                    if properties.is_some_and(|properties| properties.contains_key(name)) {
                        continue;
                    }
                    let normalized = with_child_ref_budget(traversal, |traversal| {
                        normalize_input(child, additional, root, traversal, additional_options)
                    });
                    fields.insert(name.clone(), normalized);
                }
            }
        }
        return match original_layout {
            Some(layout) => struct_with_fields(&layout, fields),
            None => VmValue::dict(fields),
        };
    }
    if let Some(items) = collection_items(&normalized)
        .filter(|_| schema.contains_key("items") || schema.contains_key("prefix_items"))
    {
        let values = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let Some(item_schema) = item_schema(schema, index) else {
                    return item.clone();
                };
                with_child_ref_budget(traversal, |traversal| {
                    normalize_input(item, item_schema, root, traversal, options)
                })
            })
            .collect::<Vec<_>>();
        return if matches!(normalized, VmValue::Set(_)) {
            VmValue::set(values)
        } else {
            VmValue::list(values)
        };
    }
    normalized
}

fn struct_with_fields(layout: &StructLayout, fields: crate::value::DictMap) -> VmValue {
    let mut field_names = layout.field_names().to_vec();
    for key in fields.keys() {
        if layout.field_index(key).is_none() {
            field_names.push(key.to_string());
        }
    }
    VmValue::struct_instance_with_layout(layout.struct_name().to_string(), field_names, fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_validator_cache_reuses_validators() {
        let first_schema: serde_json::Value =
            serde_json::from_str(r#"{"type":"string","minLength":2}"#).unwrap();
        let second_schema: serde_json::Value =
            serde_json::from_str(r#"{"minLength":2,"type":"string"}"#).unwrap();
        let CompiledValidator::Ready(first) = compile_validator(&first_schema) else {
            panic!("valid schema did not compile");
        };
        let CompiledValidator::Ready(second) = compile_validator(&second_schema) else {
            panic!("cached schema did not compile");
        };
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn compiled_validator_cache_does_not_retain_literal_schema_data() {
        let schema = serde_json::json!({"const": "sensitive-value"});
        let CompiledValidator::Ready(first) = compile_validator(&schema) else {
            panic!("valid schema did not compile");
        };
        let CompiledValidator::Ready(second) = compile_validator(&schema) else {
            panic!("valid schema did not compile");
        };
        assert!(!Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn json_pointer_paths_distinguish_array_indices_from_numeric_keys() {
        let instance = serde_json::json!({
            "items": [{"name": false}],
            "123": {"value": false}
        });
        assert_eq!(
            json_pointer_to_harn_path("/items/0/name", &instance),
            "items[0].name"
        );
        assert_eq!(
            json_pointer_to_harn_path("/123/value", &instance),
            "123.value"
        );
    }
}
