use std::collections::BTreeMap;

use crate::value::VmValue;

use super::canonicalize::{canonicalize_schema_value, SubschemaShape, SUBSCHEMA_KEYWORDS};
use super::limits::{DEFAULT_SCHEMA_MAX_DEPTH, DEFAULT_SCHEMA_MAX_REF_EXPANSIONS};
use super::transform::{merge_schema_dicts, schema_partial_dict};
use super::validate::{validate_schema_value, ValidationOptions};
use super::{
    normalize_provider_json_schema, reject_unsatisfiable_output_schema, schema_assert_param,
    schema_decode_json_value, schema_is_value, schema_report_value, schema_result_value,
    schema_to_json_schema_value, schema_to_openapi_schema_value, vm_value_to_serde_json,
};

fn s(v: &str) -> VmValue {
    VmValue::string(v)
}

fn make_dict(pairs: Vec<(&str, VmValue)>) -> crate::value::DictMap {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn make_vm_dict(pairs: Vec<(&str, VmValue)>) -> VmValue {
    VmValue::dict(make_dict(pairs))
}

fn make_list(items: Vec<VmValue>) -> VmValue {
    VmValue::list(items)
}

fn decoded_json_value(data: &VmValue, schema: &VmValue, apply_defaults: bool) -> VmValue {
    let result = schema_decode_json_value(data, schema, apply_defaults);
    let VmValue::EnumVariant(result) = result else {
        panic!("expected Result");
    };
    assert!(result.is_variant("Result", "Ok"), "{result:?}");
    result.fields.first().expect("Ok payload").clone()
}

#[test]
fn byte_schemas_describe_the_existing_json_carrier() {
    let schema = make_vm_dict(vec![("type", s("bytes"))]);
    let bytes = VmValue::Bytes(std::sync::Arc::new(vec![0, 255, 128]));
    assert!(schema_is_value(&bytes, &schema).unwrap());
    let projected = schema_to_json_schema_value(&schema).unwrap();
    let json = vm_value_to_serde_json(&projected);
    assert_eq!(json["type"], "object");
    assert_eq!(
        json["properties"][super::BYTES_B64_TAG]["contentEncoding"],
        "base64"
    );
    let validator = jsonschema::draft202012::new(&json).expect("valid JSON Schema");
    assert!(validator.is_valid(&super::tagged_bytes_json(&[0, 255, 128])));
    for invalid in [
        serde_json::json!({}),
        serde_json::json!({(super::BYTES_B64_TAG): 3}),
        serde_json::json!({(super::BYTES_B64_TAG): "", "extra": true}),
    ] {
        assert!(!validator.is_valid(&invalid), "{invalid}");
    }
    let openapi = schema_to_openapi_schema_value(&schema).unwrap();
    let openapi = vm_value_to_serde_json(&openapi);
    assert_eq!(openapi["type"], "object");
    assert_eq!(
        openapi["properties"][super::BYTES_B64_TAG]["format"],
        "byte"
    );
    assert!(openapi["properties"][super::BYTES_B64_TAG]
        .get("contentEncoding")
        .is_none());
}

#[test]
fn json_byte_decoding_is_strict_and_schema_directed() {
    let schema = make_vm_dict(vec![("type", s("bytes"))]);
    for bytes in [vec![], vec![0, 255, 128]] {
        let wire = super::json_to_vm_value(&super::tagged_bytes_json(&bytes));
        assert!(wire.as_dict().is_some());
        let decoded = decoded_json_value(&wire, &schema, false);
        assert_eq!(decoded.as_bytes(), Some(bytes.as_slice()));
        assert!(!schema_is_value(&wire, &schema).unwrap());
        let untyped = make_vm_dict(vec![("type", s("any"))]);
        let ordinary = decoded_json_value(&wire, &untyped, false);
        assert!(ordinary.as_dict().is_some());
        assert_eq!(
            vm_value_to_serde_json(&ordinary),
            vm_value_to_serde_json(&wire)
        );
    }
    for invalid in [
        serde_json::json!({(super::BYTES_B64_TAG): "AB=="}),
        serde_json::json!({(super::BYTES_B64_TAG): "AA"}),
        serde_json::json!({(super::BYTES_B64_TAG): "AA==\n"}),
        serde_json::json!({(super::BYTES_B64_TAG): "AA==", "extra": true}),
        serde_json::json!({(super::BYTES_B64_TAG): 3}),
        serde_json::json!("AA=="),
    ] {
        let invalid = super::json_to_vm_value(&invalid);
        let decoded = schema_decode_json_value(&invalid, &schema, true);
        assert!(
            matches!(decoded, VmValue::EnumVariant(value) if value.is_variant("Result", "Err"))
        );
    }
}

#[test]
fn json_byte_decoding_reuses_refs_unions_and_collection_traversal() {
    let schema = super::json_to_vm_value(&serde_json::json!({
        "type": "dict",
        "properties": {
            "items": {"type": "list", "items": {"$ref": "#/definitions/Blob"}},
            "by_name": {"type": "dict", "additional_properties": {"$ref": "#/definitions/Blob"}},
            "choice": {"union": [{"type": "string"}, {"$ref": "#/definitions/Blob"}]},
            "defaulted": {"type": "string", "default": "ready"}
        },
        "definitions": {"Blob": {"type": "bytes"}}
    }));
    let wire = super::json_to_vm_value(&serde_json::json!({
        "items": [super::tagged_bytes_json(&[255]), super::tagged_bytes_json(&[254])],
        "by_name": {"empty": super::tagged_bytes_json(&[])},
        "choice": super::tagged_bytes_json(&[0, 255])
    }));
    for defaults in [false, true] {
        let decoded = decoded_json_value(&wire, &schema, defaults);
        let fields = decoded.as_dict().unwrap();
        let VmValue::List(items) = &fields["items"] else {
            panic!("items")
        };
        assert_eq!(items[0].as_bytes(), Some([255].as_slice()));
        assert_eq!(items[1].as_bytes(), Some([254].as_slice()));
        assert_eq!(
            fields["by_name"].as_dict().unwrap()["empty"].as_bytes(),
            Some([].as_slice())
        );
        assert_eq!(fields["choice"].as_bytes(), Some([0, 255].as_slice()));
        assert_eq!(fields.contains_key("defaulted"), defaults);
    }
}

fn assert_schema_error_contains(schema: &VmValue, expected: &str) {
    match canonicalize_schema_value(schema) {
        Ok(value) => panic!("expected schema error containing {expected:?}, got {value:?}"),
        Err(error) => assert!(
            error.contains(expected),
            "expected schema error containing {expected:?}, got {error:?}"
        ),
    }
}

fn deep_properties_schema(depth: usize) -> VmValue {
    let mut schema = make_vm_dict(vec![("type", s("string"))]);
    for _ in 0..depth {
        schema = make_vm_dict(vec![
            ("type", s("dict")),
            ("properties", make_vm_dict(vec![("node", schema)])),
        ]);
    }
    schema
}

fn deep_items_schema(depth: usize) -> VmValue {
    let mut schema = make_vm_dict(vec![("type", s("string"))]);
    for _ in 0..depth {
        schema = make_vm_dict(vec![("type", s("list")), ("items", schema)]);
    }
    schema
}

fn deep_ref_chain_schema(depth: usize) -> VmValue {
    let mut definitions = BTreeMap::new();
    for index in 0..depth {
        let schema = if index + 1 == depth {
            make_vm_dict(vec![("type", s("string"))])
        } else {
            make_vm_dict(vec![(
                "$ref",
                s(&format!("#/definitions/Node{}", index + 1)),
            )])
        };
        definitions.insert(format!("Node{index}"), schema);
    }
    make_vm_dict(vec![
        ("$ref", s("#/definitions/Node0")),
        ("definitions", VmValue::dict(definitions)),
    ])
}

fn deep_node_value(depth: usize) -> VmValue {
    let mut value = s("ok");
    for _ in 0..depth {
        value = make_vm_dict(vec![("node", value)]);
    }
    value
}

fn deep_list_value(depth: usize) -> VmValue {
    let mut value = s("ok");
    for _ in 0..depth {
        value = make_list(vec![value]);
    }
    value
}

#[test]
fn normalize_json_schema_types() {
    let schema = make_vm_dict(vec![
        ("type", s("object")),
        (
            "properties",
            make_vm_dict(vec![("name", make_vm_dict(vec![("type", s("string"))]))]),
        ),
    ]);
    let normalized = canonicalize_schema_value(&schema).unwrap();
    let dict = normalized.as_dict().unwrap();
    assert_eq!(dict.get("type").unwrap().display(), "dict");
    let props = dict.get("properties").unwrap().as_dict().unwrap();
    assert_eq!(
        props
            .get("name")
            .unwrap()
            .as_dict()
            .unwrap()
            .get("type")
            .unwrap()
            .display(),
        "string"
    );
}

#[test]
fn dollar_defs_refs_validate_and_round_trip() {
    let schema = make_vm_dict(vec![
        ("type", s("object")),
        (
            "properties",
            make_vm_dict(vec![(
                "expected_hash",
                make_vm_dict(vec![("$ref", s("#/$defs/sha256Label"))]),
            )]),
        ),
        (
            "$defs",
            make_vm_dict(vec![(
                "sha256Label",
                make_vm_dict(vec![
                    ("type", s("string")),
                    ("pattern", s("^sha256:[0-9a-f]{64}$")),
                ]),
            )]),
        ),
    ]);

    let normalized = canonicalize_schema_value(&schema).unwrap();
    assert!(normalized.as_dict().unwrap().contains_key("$defs"));
    assert!(schema_is_value(
        &make_vm_dict(vec![(
            "expected_hash",
            s("sha256:0000000000000000000000000000000000000000000000000000000000000000"),
        )]),
        &normalized,
    )
    .unwrap());
    assert!(!schema_is_value(
        &make_vm_dict(vec![("expected_hash", s("sha256:nothex"))]),
        &normalized,
    )
    .unwrap());

    let exported = schema_to_json_schema_value(&normalized).unwrap();
    let exported_dict = exported.as_dict().unwrap();
    assert!(exported_dict.contains_key("$defs"));
    let expected_hash = exported_dict
        .get("properties")
        .and_then(VmValue::as_dict)
        .and_then(|properties| properties.get("expected_hash"))
        .and_then(VmValue::as_dict)
        .expect("expected_hash property schema");
    assert_eq!(
        expected_hash.get("$ref").map(VmValue::display),
        Some("#/$defs/sha256Label".to_string())
    );
}

#[test]
fn direct_self_ref_schema_is_rejected() {
    let schema = make_vm_dict(vec![("$ref", s("#"))]);
    assert_schema_error_contains(&schema, "cyclic schema reference: # -> #");
}

#[test]
fn two_node_ref_cycle_is_rejected() {
    let schema = make_vm_dict(vec![(
        "definitions",
        make_vm_dict(vec![
            ("A", make_vm_dict(vec![("$ref", s("#/definitions/B"))])),
            ("B", make_vm_dict(vec![("$ref", s("#/definitions/A"))])),
        ]),
    )]);

    assert_schema_error_contains(
        &schema,
        "cyclic schema reference: #/definitions/A -> #/definitions/B -> #/definitions/A",
    );
}

#[test]
fn deep_properties_schema_is_rejected_at_depth_limit() {
    let schema = deep_properties_schema(DEFAULT_SCHEMA_MAX_DEPTH + 1);
    assert_schema_error_contains(&schema, "schema depth exceeded (128)");
}

#[test]
fn deep_items_schema_is_rejected_at_depth_limit() {
    let schema = deep_items_schema(DEFAULT_SCHEMA_MAX_DEPTH + 1);
    assert_schema_error_contains(&schema, "schema depth exceeded (128)");
}

#[test]
fn many_refs_are_rejected_at_expansion_limit() {
    let mut properties = BTreeMap::new();
    for index in 0..=DEFAULT_SCHEMA_MAX_REF_EXPANSIONS {
        properties.insert(
            format!("p{index}"),
            make_vm_dict(vec![("$ref", s("#/definitions/String"))]),
        );
    }

    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        ("properties", VmValue::dict(properties)),
        (
            "definitions",
            make_vm_dict(vec![("String", make_vm_dict(vec![("type", s("string"))]))]),
        ),
    ]);

    assert_schema_error_contains(&schema, "schema $ref expansion limit exceeded (256)");
}

/// A `$ref` item schema costs one expansion per element, which is ordinary work
/// and must not be charged against a document-wide budget.
///
/// Spending the budget across the whole value made validation reject data for
/// being large: past the 256th element every remaining element failed with
/// "schema $ref expansion limit exceeded", naming the data when the data was
/// fine. Observed on a real host response — `run_command` returns
/// `process_cleanup.reaped_children`, an array whose items are a `$ref`, and on
/// a busy machine the whole call threw rather than returning its result.
#[test]
fn a_wide_array_of_ref_items_is_not_charged_a_document_wide_budget() {
    let schema = make_vm_dict(vec![
        ("type", s("list")),
        (
            "items",
            make_vm_dict(vec![("$ref", s("#/definitions/Int"))]),
        ),
        (
            "definitions",
            make_vm_dict(vec![("Int", make_vm_dict(vec![("type", s("int"))]))]),
        ),
    ]);
    let canonical = canonicalize_schema_value(&schema).expect("schema canonicalizes");

    let width = DEFAULT_SCHEMA_MAX_REF_EXPANSIONS * 4;
    let value = make_list((0..width).map(|index| VmValue::Int(index as i64)).collect());
    let report = validate_schema_value(
        &value,
        &canonical,
        ValidationOptions {
            apply_defaults: false,
        },
    );
    assert!(
        report.errors.is_empty(),
        "a {width}-element array of ints should validate, got {:?}",
        report.errors
    );

    // The budget still has to catch a genuinely bad element anywhere in the
    // array, so the fix must not have turned validation off past element 256.
    let mut mixed = (0..width)
        .map(|index| VmValue::Int(index as i64))
        .collect::<Vec<_>>();
    mixed[width - 1] = s("not an int");
    let report = validate_schema_value(
        &make_list(mixed),
        &canonical,
        ValidationOptions {
            apply_defaults: false,
        },
    );
    assert_eq!(
        report.errors.len(),
        1,
        "the last element is still checked: {:?}",
        report.errors
    );
}

#[test]
fn deep_ref_chain_is_rejected_at_depth_limit() {
    let schema = deep_ref_chain_schema(DEFAULT_SCHEMA_MAX_DEPTH + 2);
    assert_schema_error_contains(&schema, "schema depth exceeded (128)");
}

#[test]
fn normal_nested_schema_within_limit_still_passes() {
    let schema = deep_properties_schema(8);
    let data = deep_node_value(8);
    assert!(schema_is_value(&data, &schema).unwrap());
}

#[test]
fn validation_depth_limit_returns_error_without_panicking() {
    let schema = deep_items_schema(DEFAULT_SCHEMA_MAX_DEPTH + 1);
    let data = deep_list_value(DEFAULT_SCHEMA_MAX_DEPTH + 1);
    let result = validate_schema_value(
        &data,
        &schema,
        ValidationOptions {
            apply_defaults: false,
        },
    );

    assert!(
        result
            .errors
            .iter()
            .any(|error| error.message.contains("schema depth exceeded (128)")),
        "expected depth-limit error, got {:?}",
        result.errors
    );
}

#[test]
fn validation_ref_cycle_returns_error_without_panicking() {
    let schema = make_vm_dict(vec![("$ref", s("#"))]);
    let result = validate_schema_value(
        &s("ok"),
        &schema,
        ValidationOptions {
            apply_defaults: false,
        },
    );

    assert!(
        result
            .errors
            .iter()
            .any(|error| error.message.contains("cyclic schema reference: # -> #")),
        "expected cyclic-ref error, got {:?}",
        result.errors
    );
}

#[test]
fn runtime_param_schema_cycles_are_rejected() {
    let schema = make_vm_dict(vec![("$ref", s("#"))]);
    let error = schema_assert_param(&s("ok"), "payload", &schema)
        .expect_err("cyclic parameter schema must be rejected");

    assert!(
        error
            .to_string()
            .contains("cyclic schema reference: # -> #"),
        "expected cyclic-ref error, got {error:?}"
    );
}

/// The request side of the same budget.
///
/// The schema here holds a single `$ref`; the breadth is in the *value*, which
/// is where a caller's data lives. Each field costs one expansion, so charging
/// them to one budget rejected a parameter for having many keys.
#[test]
fn a_wide_object_param_is_not_charged_a_document_wide_budget() {
    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        (
            "additional_properties",
            make_vm_dict(vec![("$ref", s("#/definitions/Str"))]),
        ),
        (
            "definitions",
            make_vm_dict(vec![("Str", make_vm_dict(vec![("type", s("string"))]))]),
        ),
    ]);

    let width = DEFAULT_SCHEMA_MAX_REF_EXPANSIONS * 2;
    let mut fields = BTreeMap::new();
    for index in 0..width {
        fields.insert(format!("f{index:04}"), s("ok"));
    }

    schema_assert_param(&VmValue::dict(fields.clone()), "payload", &schema)
        .expect("a wide object parameter should validate");

    // And a wrong field past the old cutoff is still reported.
    let last = format!("f{:04}", width - 1);
    fields.insert(last.clone(), VmValue::Int(7));
    let error = schema_assert_param(&VmValue::dict(fields), "payload", &schema)
        .expect_err("the last field is still checked");
    assert!(
        error.to_string().contains(&format!("payload.{last}")),
        "expected the offending field to be named, got {error:?}"
    );
}

#[test]
fn validate_additional_properties_false() {
    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        ("additional_properties", VmValue::Bool(false)),
        (
            "properties",
            make_vm_dict(vec![("name", make_vm_dict(vec![("type", s("string"))]))]),
        ),
    ]);
    let result = schema_result_value(
        &make_vm_dict(vec![("name", s("Ada")), ("extra", s("x"))]),
        &schema,
        false,
    );
    assert!(matches!(
        result,
        VmValue::EnumVariant(enum_variant) if enum_variant.is_variant("Result", "Err")
    ));
}

#[test]
fn schema_report_includes_structured_issues() {
    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        (
            "properties",
            make_vm_dict(vec![
                (
                    "age",
                    make_vm_dict(vec![("type", s("int")), ("min", VmValue::Int(0))]),
                ),
                (
                    "name",
                    make_vm_dict(vec![("type", s("string")), ("min_length", VmValue::Int(2))]),
                ),
            ]),
        ),
    ]);
    let report = schema_report_value(
        &make_vm_dict(vec![("age", VmValue::Int(-1)), ("name", s("A"))]),
        &schema,
        false,
    );
    let payload = report.as_dict().expect("schema_report returns a dict");
    assert!(matches!(payload.get("ok"), Some(VmValue::Bool(false))));
    assert!(
        payload.contains_key("value"),
        "failed validation still reports the normalized value"
    );

    let errors = match payload.get("errors") {
        Some(VmValue::List(items)) => items.clone(),
        other => panic!("expected errors list, got {other:?}"),
    };
    assert_eq!(errors.len(), 2);
    assert!(
        errors.iter().any(|error| {
            let message = error.display();
            message.contains("at age:") && message.contains("minimum")
        }),
        "expected path-aware age error, got: {errors:?}"
    );

    let issues = match payload.get("issues") {
        Some(VmValue::List(items)) => items.clone(),
        other => panic!("expected issues list, got {other:?}"),
    };
    assert_eq!(issues.len(), 2);
    assert!(issues.iter().any(|issue| {
        issue
            .as_dict()
            .and_then(|dict| dict.get("path"))
            .is_some_and(|path| path.display() == "age")
    }));
}

#[test]
fn validate_union_type_array_input() {
    let schema = make_vm_dict(vec![("type", make_list(vec![s("string"), s("integer")]))]);
    assert!(schema_is_value(&VmValue::Int(4), &schema).unwrap());
    assert!(schema_is_value(&s("ok"), &schema).unwrap());
    assert!(!schema_is_value(&VmValue::Bool(true), &schema).unwrap());
}

#[test]
fn all_of_still_applies_sibling_constraints() {
    let schema = make_vm_dict(vec![
        (
            "all_of",
            make_list(vec![make_vm_dict(vec![("type", s("string"))])]),
        ),
        ("min_length", VmValue::Int(3)),
    ]);

    assert!(schema_is_value(&s("abc"), &schema).unwrap());
    assert!(!schema_is_value(&s("ab"), &schema).unwrap());
}

#[test]
fn union_still_applies_sibling_constraints() {
    let schema = make_vm_dict(vec![
        (
            "union",
            make_list(vec![
                make_vm_dict(vec![("type", s("string"))]),
                make_vm_dict(vec![("type", s("int"))]),
            ]),
        ),
        ("enum", make_list(vec![s("allowed"), VmValue::Int(7)])),
    ]);

    assert!(schema_is_value(&s("allowed"), &schema).unwrap());
    assert!(schema_is_value(&VmValue::Int(7), &schema).unwrap());
    assert!(!schema_is_value(&s("blocked"), &schema).unwrap());
}

#[test]
fn union_accepts_overlapping_branches_and_exports_as_any_of() {
    let branch = make_vm_dict(vec![("type", s("string"))]);
    let schema = make_vm_dict(vec![("union", make_list(vec![branch.clone(), branch]))]);

    assert!(schema_is_value(&s("overlap"), &schema).unwrap());
    let exported = schema_to_json_schema_value(&schema).unwrap();
    let dict = exported.as_dict().expect("exported schema object");
    assert!(dict.contains_key("anyOf"));
    assert!(!dict.contains_key("oneOf"));
}

#[test]
fn union_defaults_come_from_the_matching_same_shape_branch() {
    let branch = |tag: &str, field: &str, default: &str| {
        make_vm_dict(vec![
            ("type", s("dict")),
            (
                "properties",
                make_vm_dict(vec![
                    ("kind", make_vm_dict(vec![("const", s(tag))])),
                    (
                        field,
                        make_vm_dict(vec![("type", s("string")), ("default", s(default))]),
                    ),
                ]),
            ),
            ("required", make_list(vec![s("kind")])),
        ])
    };
    let schema = make_vm_dict(vec![(
        "union",
        make_list(vec![branch("a", "alpha", "A"), branch("b", "beta", "B")]),
    )]);
    let result = validate_schema_value(
        &make_vm_dict(vec![("kind", s("b"))]),
        &schema,
        ValidationOptions {
            apply_defaults: true,
        },
    );

    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let fields = result.value.as_dict().expect("defaulted dict");
    assert!(matches!(fields.get("beta"), Some(VmValue::String(value)) if value.as_str() == "B"));
    assert!(!fields.contains_key("alpha"));
}

#[test]
fn nullable_constraints_agree_across_validation_parameter_and_export() {
    for constraints in [
        serde_json::json!({"type": "string", "enum": ["harn", "host_bridge"]}),
        serde_json::json!({"const": "harn"}),
        serde_json::json!({"union": [{"const": "harn"}, {"const": "host_bridge"}]}),
        serde_json::json!({"all_of": [{"type": "string"}, {"enum": ["harn", "host_bridge"]}]}),
        serde_json::json!({
            "$ref": "#/definitions/Executor",
            "definitions": {"Executor": {"enum": ["harn", "host_bridge"]}}
        }),
    ] {
        let mut constraints = constraints.as_object().unwrap().clone();
        constraints.insert("nullable".into(), serde_json::Value::Bool(true));
        let schema = super::json_to_vm_value(&serde_json::Value::Object(constraints));
        let exported = schema_to_json_schema_value(&schema).unwrap();
        let exported = vm_value_to_serde_json(&exported);
        let validator = jsonschema::draft202012::new(&exported).unwrap();
        for (value, expected) in [
            (s("harn"), true),
            (VmValue::Nil, true),
            (s("foreign"), false),
        ] {
            assert_eq!(
                schema_is_value(&value, &schema).unwrap(),
                expected,
                "{exported}: {value:?}"
            );
            let report = schema_report_value(&value, &schema, false);
            assert!(matches!(
                report.as_dict().unwrap().get("ok"),
                Some(VmValue::Bool(actual)) if *actual == expected
            ));
            assert_eq!(
                schema_assert_param(&value, "executor", &schema).is_ok(),
                expected
            );
            assert_eq!(
                validator.is_valid(&vm_value_to_serde_json(&value)),
                expected
            );
        }
    }
}

#[test]
fn enum_constraints_apply_to_collection_values() {
    let list_schema = make_vm_dict(vec![(
        "enum",
        make_list(vec![make_list(vec![VmValue::Int(1), VmValue::Int(2)])]),
    )]);
    assert!(schema_is_value(
        &make_list(vec![VmValue::Int(1), VmValue::Int(2)]),
        &list_schema
    )
    .unwrap());
    assert!(!schema_is_value(
        &make_list(vec![VmValue::Int(2), VmValue::Int(1)]),
        &list_schema
    )
    .unwrap());

    let dict_schema = make_vm_dict(vec![(
        "enum",
        make_list(vec![make_vm_dict(vec![("name", s("Ada"))])]),
    )]);
    assert!(schema_is_value(&make_vm_dict(vec![("name", s("Ada"))]), &dict_schema).unwrap());
    assert!(!schema_is_value(&make_vm_dict(vec![("name", s("Grace"))]), &dict_schema).unwrap());
}

#[test]
fn export_openapi_nullable() {
    let schema = make_vm_dict(vec![
        ("type", s("string")),
        ("nullable", VmValue::Bool(true)),
    ]);
    let exported = schema_to_openapi_schema_value(&schema).unwrap();
    let dict = exported.as_dict().unwrap();
    assert_eq!(dict.get("type").unwrap().display(), "string");
    assert_eq!(dict.get("nullable").unwrap().display(), "true");
}

#[test]
fn export_openapi_nullable_type_union() {
    let schema = make_vm_dict(vec![("type", make_list(vec![s("string"), s("null")]))]);
    let exported = schema_to_openapi_schema_value(&schema).unwrap();
    let dict = exported.as_dict().unwrap();
    assert_eq!(dict.get("type").unwrap().display(), "string");
    assert_eq!(dict.get("nullable").unwrap().display(), "true");
    assert!(!dict.contains_key("oneOf"));
}

#[test]
fn export_json_schema_omits_invalid_any_type() {
    let schema = make_vm_dict(vec![("type", s("any"))]);
    let exported = schema_to_json_schema_value(&schema).unwrap();
    let dict = exported.as_dict().unwrap();
    assert!(!dict.contains_key("type"));
}

#[test]
fn export_json_schema_emits_required_empty_for_object_properties() {
    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        ("properties", make_vm_dict(vec![])),
    ]);

    let exported = schema_to_json_schema_value(&schema).unwrap();
    let dict = exported.as_dict().unwrap();

    assert_eq!(dict.get("type").unwrap().display(), "object");
    assert!(dict
        .get("properties")
        .unwrap()
        .as_dict()
        .unwrap()
        .is_empty());
    assert!(matches!(
        dict.get("required"),
        Some(VmValue::List(items)) if items.is_empty()
    ));
}

#[test]
fn export_json_schema_emits_nested_required_empty() {
    let schema = make_vm_dict(vec![
        ("type", s("dict")),
        (
            "properties",
            make_vm_dict(vec![(
                "options",
                make_vm_dict(vec![
                    ("type", s("dict")),
                    (
                        "properties",
                        make_vm_dict(vec![("limit", make_vm_dict(vec![("type", s("int"))]))]),
                    ),
                ]),
            )]),
        ),
        ("required", make_list(vec![s("options")])),
    ]);

    let exported = schema_to_json_schema_value(&schema).unwrap();
    let options = exported
        .as_dict()
        .and_then(|dict| dict.get("properties"))
        .and_then(VmValue::as_dict)
        .and_then(|properties| properties.get("options"))
        .and_then(VmValue::as_dict)
        .expect("options property schema");

    assert!(matches!(
        options.get("required"),
        Some(VmValue::List(items)) if items.is_empty()
    ));
}

#[test]
fn json_schema_unique_items_validates_lists_without_requiring_harn_set() {
    let schema = make_vm_dict(vec![
        ("type", s("array")),
        ("uniqueItems", VmValue::Bool(true)),
    ]);
    assert!(schema_is_value(&make_list(vec![VmValue::Int(1), VmValue::Int(2)]), &schema).unwrap());
    assert!(!schema_is_value(&make_list(vec![VmValue::Int(1), VmValue::Int(1)]), &schema).unwrap());
}

#[test]
fn json_schema_fractional_multiple_of_accepts_and_rejects_consistently() {
    let schema = make_vm_dict(vec![
        ("type", s("number")),
        ("multipleOf", VmValue::Float(0.25)),
    ]);

    assert!(schema_is_value(&VmValue::Float(1.5), &schema).unwrap());
    assert!(!schema_is_value(&VmValue::Float(1.3), &schema).unwrap());

    let decimal_tenth = make_vm_dict(vec![
        ("type", s("number")),
        ("multiple_of", VmValue::Float(0.1)),
    ]);
    let camel_tenth = make_vm_dict(vec![
        ("type", s("number")),
        ("multipleOf", VmValue::Float(0.1)),
    ]);
    assert!(schema_is_value(&VmValue::Float(0.3), &decimal_tenth).unwrap());
    assert!(!schema_is_value(&VmValue::Float(0.31), &decimal_tenth).unwrap());
    assert_eq!(
        vm_value_to_serde_json(&schema_to_json_schema_value(&decimal_tenth).unwrap()),
        vm_value_to_serde_json(&schema_to_json_schema_value(&camel_tenth).unwrap())
    );

    let invalid = make_vm_dict(vec![
        ("type", s("number")),
        ("multipleOf", VmValue::Float(0.0)),
    ]);
    assert_schema_error_contains(&invalid, "greater than zero");

    let decimal = make_vm_dict(vec![
        ("type", s("number")),
        (
            "multipleOf",
            VmValue::decimal(rust_decimal::Decimal::new(1, 1)),
        ),
    ]);
    assert_schema_error_contains(&decimal, "finite number greater than zero");
}

#[test]
fn json_schema_large_integer_multiple_of_is_exact() {
    const LARGE: i64 = 9_007_199_254_740_993;
    let schema = make_vm_dict(vec![
        ("type", s("int")),
        ("multipleOf", VmValue::Int(LARGE)),
    ]);

    assert!(schema_is_value(&VmValue::Int(LARGE), &schema).unwrap());
    assert!(!schema_is_value(&VmValue::Int(LARGE - 1), &schema).unwrap());

    let nested = make_vm_dict(vec![
        ("type", s("dict")),
        (
            "properties",
            make_vm_dict(vec![(
                "count",
                make_vm_dict(vec![
                    ("type", s("int")),
                    ("multipleOf", VmValue::Int(LARGE)),
                ]),
            )]),
        ),
    ]);
    assert!(schema_is_value(&make_vm_dict(vec![("count", VmValue::Int(LARGE))]), &nested).unwrap());
    assert!(!schema_is_value(
        &make_vm_dict(vec![("count", VmValue::Int(LARGE - 1))]),
        &nested
    )
    .unwrap());

    let untyped = make_vm_dict(vec![("multipleOf", VmValue::Int(LARGE))]);
    assert!(schema_is_value(&VmValue::Int(LARGE), &untyped).unwrap());
    assert!(!schema_is_value(&VmValue::Int(LARGE - 1), &untyped).unwrap());
    assert!(!schema_is_value(&VmValue::Float((LARGE - 1) as f64), &untyped).unwrap());
    assert!(schema_is_value(&VmValue::Float(0.0), &untyped).unwrap());

    const EXACT_FLOAT_DIVISOR: i64 = 1_i64 << 54;
    let exact_float = make_vm_dict(vec![("multipleOf", VmValue::Int(EXACT_FLOAT_DIVISOR))]);
    assert!(schema_is_value(&VmValue::Float(EXACT_FLOAT_DIVISOR as f64), &exact_float).unwrap());
    assert!(!schema_is_value(
        &VmValue::Float((EXACT_FLOAT_DIVISOR - 2) as f64),
        &exact_float
    )
    .unwrap());

    let numeric = make_vm_dict(vec![("type", s("number")), ("multipleOf", VmValue::Int(2))]);
    assert!(schema_is_value(&VmValue::Float(4.0), &numeric).unwrap());
    assert!(!schema_is_value(&VmValue::Float(3.0), &numeric).unwrap());
}

#[test]
fn jsonschema_dependency_does_not_change_typed_serde_number_shape() {
    #[derive(Debug, PartialEq, serde::Deserialize, serde::Serialize)]
    struct Measurement {
        ratio: f64,
    }

    let encoded = serde_json::to_value(Measurement { ratio: 0.2 }).unwrap();
    assert_eq!(encoded, serde_json::json!({"ratio": 0.2}));
    assert_eq!(
        serde_json::from_value::<Measurement>(encoded).unwrap(),
        Measurement { ratio: 0.2 }
    );
}

#[test]
fn json_schema_export_preserves_integer_constraints() {
    const LARGE: i64 = 9_007_199_254_740_993;
    let minimum = make_vm_dict(vec![("type", s("int")), ("minimum", VmValue::Int(LARGE))]);
    assert!(schema_is_value(&VmValue::Int(LARGE), &minimum).unwrap());
    assert!(!schema_is_value(&VmValue::Int(LARGE - 1), &minimum).unwrap());

    let maximum = make_vm_dict(vec![("type", s("int")), ("maximum", VmValue::Int(LARGE))]);
    assert!(schema_is_value(&VmValue::Int(LARGE), &maximum).unwrap());
    assert!(!schema_is_value(&VmValue::Int(LARGE + 1), &maximum).unwrap());

    let schema = make_vm_dict(vec![
        ("type", s("int")),
        ("minimum", VmValue::Int(LARGE)),
        ("maximum", VmValue::Int(LARGE + 2)),
        ("multipleOf", VmValue::Int(LARGE)),
    ]);
    let exported = schema_to_json_schema_value(&schema).unwrap();
    let dict = exported.as_dict().expect("exported schema dict");

    assert!(matches!(dict.get("minimum"), Some(VmValue::Int(value)) if *value == LARGE));
    assert!(matches!(dict.get("maximum"), Some(VmValue::Int(value)) if *value == LARGE + 2));
    assert!(matches!(dict.get("multipleOf"), Some(VmValue::Int(value)) if *value == LARGE));
}

#[test]
fn json_schema_rejects_non_finite_or_non_interface_numeric_constraints() {
    let decimal_minimum = make_vm_dict(vec![
        ("type", s("number")),
        (
            "minimum",
            VmValue::decimal(rust_decimal::Decimal::new(1, 1)),
        ),
    ]);
    assert_schema_error_contains(&decimal_minimum, "minimum must be a finite number");

    let infinite_maximum = make_vm_dict(vec![
        ("type", s("number")),
        ("maximum", VmValue::Float(f64::INFINITY)),
    ]);
    assert_schema_error_contains(&infinite_maximum, "maximum must be a finite number");
}

#[test]
fn export_set_schema_keeps_harn_marker() {
    let schema = make_vm_dict(vec![("type", s("set"))]);
    let exported = schema_to_json_schema_value(&schema).unwrap();
    let dict = exported.as_dict().unwrap();
    assert_eq!(dict.get("type").unwrap().display(), "array");
    assert_eq!(dict.get("uniqueItems").unwrap().display(), "true");
    assert_eq!(dict.get("x-harn-type").unwrap().display(), "set");
}

#[test]
fn schema_partial_removes_required_recursively() {
    let schema = make_dict(vec![
        ("type", s("dict")),
        ("required", make_list(vec![s("nested")])),
        (
            "properties",
            make_vm_dict(vec![(
                "nested",
                make_vm_dict(vec![
                    ("type", s("dict")),
                    ("required", make_list(vec![s("x")])),
                    (
                        "properties",
                        make_vm_dict(vec![("x", make_vm_dict(vec![("type", s("int"))]))]),
                    ),
                ]),
            )]),
        ),
    ]);
    let partial = schema_partial_dict(&schema);
    assert!(!partial.contains_key("required"));
    let nested = partial
        .get("properties")
        .unwrap()
        .as_dict()
        .unwrap()
        .get("nested")
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(nested.get("required").is_none());
}

#[test]
fn merge_schema_dicts_basic() {
    let base = make_dict(vec![("type", s("dict")), ("title", s("Base"))]);
    let overrides = make_dict(vec![("title", s("Override")), ("extra", s("yes"))]);
    let merged = merge_schema_dicts(&base, &overrides);
    assert_eq!(merged.get("type").unwrap().display(), "dict");
    assert_eq!(merged.get("title").unwrap().display(), "Override");
    assert_eq!(merged.get("extra").unwrap().display(), "yes");
}

#[test]
fn pattern_validation_accepts_and_rejects_consistently() {
    // Exercises the cached-pattern path with repeated validations to make
    // sure the cache returns equivalent results to a fresh compile.
    let schema = make_vm_dict(vec![("type", s("string")), ("pattern", s(r"^[a-z]+\d+$"))]);
    for _ in 0..3 {
        assert!(schema_is_value(&s("abc123"), &schema).unwrap());
        assert!(!schema_is_value(&s("ABC123"), &schema).unwrap());
        assert!(!schema_is_value(&s("abc"), &schema).unwrap());
    }
}

#[test]
fn invalid_pattern_surfaces_a_clear_error() {
    let schema = make_vm_dict(vec![
        ("type", s("string")),
        // An unclosed character class is rejected at compile time. The
        // cache stores the error so we don't recompile every call.
        ("pattern", s("[unclosed")),
    ]);
    let result = schema_result_value(&s("anything"), &schema, false);
    let VmValue::EnumVariant(enum_variant) = result else {
        panic!("expected Result variant");
    };
    assert!(enum_variant.is_variant("Result", "Err"));
    let payload_dict = enum_variant
        .fields
        .first()
        .and_then(|value| value.as_dict().cloned())
        .expect("Err payload is a dict");
    let errors = match payload_dict.get("errors") {
        Some(VmValue::List(items)) => items.clone(),
        other => panic!("expected errors list, got {other:?}"),
    };
    assert!(
        errors.iter().any(|err| {
            let message = err.display();
            message.contains("invalid JSON Schema") && message.contains("regex")
        }),
        "expected an invalid regex error, got: {errors:?}"
    );
    // Calling again hits the cached error path and must produce the same
    // error rather than panicking on a re-compile.
    let _ = schema_result_value(&s("anything"), &schema, false);
}

fn edit_tool_call_schema(actions: &[&str]) -> serde_json::Value {
    let branches: Vec<serde_json::Value> = actions
        .iter()
        .map(|action| {
            serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "action": {"const": action},
                    "path": {"type": "string"}
                },
                "required": ["action", "path"]
            })
        })
        .collect();
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "name": {"type": "string", "enum": ["edit"]},
            "args": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "action": {"union": branches}
                },
                "required": ["action"]
            }
        },
        "required": ["name", "args"]
    })
}

fn collapse_edit_action_branches(
    mut schema: serde_json::Value,
    collapsed: &[&str],
) -> serde_json::Value {
    schema["properties"]["args"]["properties"]["action"] = serde_json::json!({
        "anyOf": [],
        "x-harn-collapsed-branches": collapsed,
    });
    schema
}

fn serialized_union_branch_count(schema: &serde_json::Value) -> usize {
    schema
        .pointer("/properties/args/properties/action/anyOf")
        .or_else(|| schema.pointer("/properties/args/properties/action/oneOf"))
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
}

/// After a rejected `edit` call (missing `action`), the next constrained
/// request must still admit at least one branch — or refuse to emit.
#[test]
fn discriminated_union_tool_after_rejected_call_keeps_or_rejects_empty_schema() {
    let actions = ["create", "replace_range", "append"];
    let mut admissible = edit_tool_call_schema(&actions);
    normalize_provider_json_schema(&mut admissible);
    reject_unsatisfiable_output_schema(&admissible)
        .expect("a live edit union must remain satisfiable");
    assert!(
        serialized_union_branch_count(&admissible) >= 1,
        "serialized schema must keep at least one action branch: {admissible}"
    );

    let mut collapsed = collapse_edit_action_branches(edit_tool_call_schema(&actions), &actions);
    normalize_provider_json_schema(&mut collapsed);
    let error = reject_unsatisfiable_output_schema(&collapsed)
        .expect_err("empty anyOf after branch collapse must be rejected before emit");
    assert_eq!(error.tool.as_deref(), Some("edit"));
    assert_eq!(
        error.collapsed_branches,
        actions.iter().map(ToString::to_string).collect::<Vec<_>>()
    );
    assert_eq!(error.path, "#/properties/args/properties/action/anyOf");
    assert_eq!(error.keyword, "anyOf");
}

#[test]
fn empty_union_rewrite_is_rejected_as_unsatisfiable() {
    let mut schema = serde_json::json!({
        "type": "object",
        "properties": {
            "name": {"enum": ["edit"]},
            "args": {"union": []}
        },
        "required": ["args"]
    });
    normalize_provider_json_schema(&mut schema);
    assert_eq!(schema["properties"]["args"]["anyOf"], serde_json::json!([]));
    let error = reject_unsatisfiable_output_schema(&schema)
        .expect_err("union: [] rewritten to anyOf: [] must not be emitted");
    assert_eq!(error.tool.as_deref(), Some("edit"));
    assert_eq!(error.keyword, "anyOf");
}

#[test]
fn empty_enum_and_impossible_required_are_rejected() {
    let empty_enum = serde_json::json!({"type": "string", "enum": []});
    let error = reject_unsatisfiable_output_schema(&empty_enum).expect_err("empty enum");
    assert_eq!(error.keyword, "enum");

    let impossible = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {},
        "required": ["action"]
    });
    let error = reject_unsatisfiable_output_schema(&impossible).expect_err("impossible required");
    assert_eq!(error.keyword, "required");
    assert_eq!(error.collapsed_branches, ["action"]);
}

#[test]
fn unsatisfiable_analysis_does_not_reject_live_alternatives() {
    let admissible = [
        serde_json::json!({
            "type": "object",
            "properties": {"optional": false}
        }),
        serde_json::json!({
            "type": "object",
            "$defs": {"unused": false}
        }),
        serde_json::json!({"not": false}),
        serde_json::json!({"if": true, "then": false, "else": false}),
        serde_json::json!({"anyOf": [false, {"type": "string"}]}),
        serde_json::json!({"oneOf": [false, {"type": "string"}]}),
        serde_json::json!({
            "properties": {"required_but_not_object_only": false},
            "required": ["required_but_not_object_only"]
        }),
    ];

    for schema in admissible {
        reject_unsatisfiable_output_schema(&schema)
            .unwrap_or_else(|error| panic!("live schema was rejected: {schema}: {error}"));
    }
}

#[test]
fn unsatisfiable_analysis_proves_only_structural_contradictions() {
    let unsatisfiable = [
        serde_json::json!(false),
        serde_json::json!({"anyOf": [false, {"enum": []}]}),
        serde_json::json!({"oneOf": [false, {"enum": []}]}),
        serde_json::json!({"allOf": [{"type": "string"}, false]}),
        serde_json::json!({
            "type": "object",
            "properties": {"required_child": false},
            "required": ["required_child"]
        }),
    ];

    for schema in unsatisfiable {
        assert!(
            reject_unsatisfiable_output_schema(&schema).is_err(),
            "structural contradiction was admitted: {schema}"
        );
    }
}

#[test]
fn typed_leaf_params_skip_only_a_delegate_that_cannot_reject() {
    let int_schema = make_vm_dict(vec![("type", s("int"))]);
    assert!(schema_assert_param(&VmValue::Int(3), "n", &int_schema).is_ok());
    assert!(schema_assert_param(&s("3"), "n", &int_schema).is_err());

    // A keyword outside the allowlist still reaches the JSON Schema delegate.
    let bounded = make_vm_dict(vec![("type", s("int")), ("min", VmValue::Int(5))]);
    assert!(schema_assert_param(&VmValue::Int(5), "n", &bounded).is_ok());
    assert!(schema_assert_param(&VmValue::Int(3), "n", &bounded).is_err());

    // The delegate sees a non-finite float as JSON null and rejects it.
    let float_schema = make_vm_dict(vec![("type", s("float"))]);
    assert!(schema_assert_param(&VmValue::Float(1.5), "x", &float_schema).is_ok());
    assert!(schema_assert_param(&VmValue::Int(2), "x", &float_schema).is_ok());
    assert!(schema_assert_param(&VmValue::Float(f64::NAN), "x", &float_schema).is_err());

    let list_schema = make_vm_dict(vec![("type", s("list"))]);
    assert!(schema_assert_param(
        &make_list(vec![s("a"), VmValue::Int(1)]),
        "xs",
        &list_schema
    )
    .is_ok());
    assert!(schema_assert_param(&s("a"), "xs", &list_schema).is_err());
    let dict_schema = make_vm_dict(vec![("type", s("dict"))]);
    assert!(schema_assert_param(&make_vm_dict(vec![("k", s("v"))]), "d", &dict_schema).is_ok());
    assert!(schema_assert_param(&VmValue::Int(1), "d", &dict_schema).is_err());

    // Element types still reach the delegate.
    let ints = make_vm_dict(vec![
        ("type", s("list")),
        ("items", make_vm_dict(vec![("type", s("int"))])),
    ]);
    assert!(schema_assert_param(&make_list(vec![VmValue::Int(1)]), "xs", &ints).is_ok());
    assert!(schema_assert_param(&make_list(vec![s("a")]), "xs", &ints).is_err());
}

#[test]
fn parameter_checks_enforce_constraints_beside_composition() {
    for (schema, good, bad) in [
        (
            serde_json::json!({"type": "object", "minProperties": 1}),
            serde_json::json!({"a": 1}),
            serde_json::json!({}),
        ),
        (
            serde_json::json!({"type": ["string", "integer"], "anyOf": [{"maximum": 1}, {"minimum": 9}]}),
            serde_json::json!(9),
            serde_json::json!(5),
        ),
        (
            serde_json::json!({"allOf": [{"type": "integer"}], "maximum": 3}),
            serde_json::json!(3),
            serde_json::json!(4),
        ),
        (
            serde_json::json!({"patternProperties": {"^x": {"type": "integer"}}, "additionalProperties": false}),
            serde_json::json!({"x": 1}),
            serde_json::json!({"y": 1}),
        ),
    ] {
        let vm_schema = super::json_to_vm_value(&schema);
        for (value, expected) in [(good, true), (bad, false)] {
            let value = super::json_to_vm_value(&value);
            assert_eq!(
                schema_assert_param(&value, "input", &vm_schema).is_ok(),
                expected,
                "{schema}: {value:?}"
            );
            assert_eq!(
                schema_is_value(&value, &vm_schema).unwrap(),
                expected,
                "{schema}: {value:?}"
            );
        }
    }
}

#[test]
fn reference_cycles_are_rejected_beneath_every_schema_keyword() {
    for (canonical, json, shape) in SUBSCHEMA_KEYWORDS {
        let child = match shape {
            SubschemaShape::Schema => serde_json::json!({"$ref": "#"}),
            SubschemaShape::List => serde_json::json!([{"$ref": "#"}]),
            SubschemaShape::Map => serde_json::json!({"child": {"$ref": "#"}}),
        };
        let schema = serde_json::json!({*json: child});
        let error = canonicalize_schema_value(&super::json_to_vm_value(&schema)).unwrap_err();
        assert!(error.contains("cyclic"), "{canonical}: {error}");
    }
}
