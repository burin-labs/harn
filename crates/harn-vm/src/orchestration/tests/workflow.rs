//! Workflow normalization and validation.
//!
//! The legacy act/verify/repair shape upgrades in place, tool-registry nodes are
//! accepted, a condition node without both true and false edges is rejected, and
//! `exit_when_verified` round-trips through serde while defaulting to false for
//! records written before the field existed.

use crate::orchestration::*;
use std::collections::BTreeMap;
#[test]
fn workflow_normalization_upgrades_legacy_act_verify_repair_shape() {
    let value = crate::stdlib::json_to_vm_value(&serde_json::json!({
        "name": "legacy",
        "act": {"mode": "llm"},
        "verify": {"kind": "verify"},
        "repair": {"mode": "agent"},
    }));
    let graph = normalize_workflow_value(&value).unwrap();
    assert_eq!(graph.type_name, "workflow_graph");
    assert!(graph.nodes.contains_key("act"));
    assert!(graph.nodes.contains_key("verify"));
    assert!(graph.nodes.contains_key("repair"));
    assert_eq!(graph.entry, "act");
}

#[test]
fn a_stage_option_nobody_reads_is_refused_by_name() {
    let refusal = |graph: serde_json::Value| {
        let value = crate::stdlib::json_to_vm_value(&graph);
        normalize_workflow_value(&value).unwrap_err().to_string()
    };
    for graph in [
        serde_json::json!({"act": {"mode": "llm", "sytem": "Be brief."}}),
        serde_json::json!({"nodes": {"act": {"mode": "llm", "sytem": "Be brief."}}}),
    ] {
        let message = refusal(graph);
        assert!(message.contains("workflow stage `act`"), "{message}");
        assert!(message.contains("sytem"), "{message}");
        assert!(!message.contains("Be brief."), "{message}");
    }
    for graph in [
        serde_json::json!({"loop_until_done": "Be brief.", "act": {"mode": "llm"}}),
        // Beside named nodes, nothing reads a model for the whole flow.
        serde_json::json!({"model": "Be brief.", "nodes": {"act": {"mode": "llm"}}}),
    ] {
        let option = graph.as_object().unwrap().keys().next().unwrap().clone();
        let message = refusal(graph);
        assert!(message.contains("workflow option"), "{message}");
        assert!(message.contains(&option), "{message}");
        assert!(!message.contains("Be brief."), "{message}");
    }
    // The shorthand reads a check's text beside the stage; a full node doesn't.
    let message = refusal(serde_json::json!({"nodes": {"check": {"assert_text": "ok"}}}));
    assert!(message.contains("assert_text"), "{message}");
}

#[test]
fn a_stage_prompt_leads_and_the_run_task_is_background() {
    let node = |prompt: Option<&str>| WorkflowNode {
        prompt: prompt.map(str::to_string),
        ..Default::default()
    };
    let both = node(Some("List the routes")).stage_task("Limit sign-ins");
    assert!(both.starts_with("List the routes\n"), "{both}");
    assert!(both.ends_with("background:\nLimit sign-ins"), "{both}");
    assert_eq!(node(None).stage_task("Limit sign-ins"), "Limit sign-ins");
    assert_eq!(
        node(Some(" ")).stage_task("Limit sign-ins"),
        "Limit sign-ins"
    );
    assert_eq!(node(Some("Same")).stage_task("Same"), "Same");
    assert_eq!(node(Some("Alone")).stage_task(""), "Alone");
}

#[test]
fn a_normalized_graph_is_accepted_again() {
    let value = crate::stdlib::json_to_vm_value(&serde_json::json!({
        "act": {"mode": "llm", "context": {"sections": []}, "unset": null},
        "verify": {"assert_text": "ok"},
    }));
    let graph = normalize_workflow_value(&value).unwrap();
    let again = crate::stdlib::json_to_vm_value(&serde_json::to_value(&graph).unwrap());
    assert_eq!(normalize_workflow_value(&again).unwrap(), graph);
}

#[test]
fn the_shorthand_accepts_every_option_it_reads() {
    let value = crate::stdlib::json_to_vm_value(&serde_json::json!({
        "name": "all", "metadata": {"ticket": 42},
        "provider": "mock", "model": "m", "model_tier": "mid", "tier": "mid",
        "temperature": 0.5, "max_tokens": 9, "mode": "llm", "done_sentinel": "END",
        "act": {}, "verify": {"assert_text": "ok"}, "repair": {},
    }));
    let graph = normalize_workflow_value(&value).unwrap();
    let act = &graph.nodes["act"];
    assert_eq!(act.mode.as_deref(), Some("llm"));
    assert_eq!(act.done_sentinel.as_deref(), Some("END"));
    assert_eq!(act.model_policy.max_tokens, Some(9));
    assert_eq!(graph.metadata["ticket"], 42);
}

#[test]
fn a_stored_bundle_with_leftover_options_still_loads() {
    let mut stored =
        serde_json::to_value(crate::orchestration::workflow_test_fixtures::pr_monitor_bundle())
            .unwrap();
    stored["workflow"]["left_over"] = true.into();
    for node in stored["workflow"]["nodes"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        node["left_over"] = true.into();
    }
    let bundle = parse_workflow_bundle_manifest(&serde_json::to_vec(&stored).unwrap()).unwrap();
    assert!(!bundle.workflow.nodes.is_empty());
}

#[test]
fn a_stage_names_its_own_model_before_the_flow() {
    let value = crate::stdlib::json_to_vm_value(&serde_json::json!({
        "provider": "mock",
        "model": "flow-model",
        "act": {"mode": "llm"},
        "verify": {"assert_text": "ok"},
        "repair": {"mode": "llm", "model_tier": "frontier"},
    }));
    let graph = normalize_workflow_value(&value).unwrap();
    let act = &graph.nodes["act"].model_policy;
    let repair = &graph.nodes["repair"].model_policy;
    assert_eq!(act.model.as_deref(), Some("flow-model"));
    assert_eq!(repair.model, None);
    assert_eq!(repair.model_tier.as_deref(), Some("frontier"));
    assert_eq!(repair.provider.as_deref(), Some("mock"));
}

#[test]
fn workflow_normalization_accepts_tool_registry_nodes() {
    let value = crate::stdlib::json_to_vm_value(&serde_json::json!({
        "name": "registry_tools",
        "entry": "implement",
        "nodes": {
            "implement": {
                "kind": "stage",
                "mode": "agent",
                "tools": {
                    "_type": "tool_registry",
                    "tools": [
                        {"name": "read", "description": "Read files"},
                        {"name": "run", "description": "Run commands"}
                    ]
                }
            }
        },
        "edges": []
    }));
    let graph = normalize_workflow_value(&value).unwrap();
    let node = graph.nodes.get("implement").unwrap();
    assert_eq!(
        crate::tool_surface::tool_names_from_spec(&node.tools),
        vec!["read", "run"]
    );
}

#[test]
fn workflow_validation_rejects_condition_without_true_false_edges() {
    let graph = WorkflowGraph {
        entry: "gate".to_string(),
        nodes: BTreeMap::from([(
            "gate".to_string(),
            WorkflowNode {
                id: Some("gate".to_string()),
                kind: "condition".to_string(),
                ..Default::default()
            },
        )]),
        edges: vec![WorkflowEdge {
            from: "gate".to_string(),
            to: "next".to_string(),
            branch: Some("true".to_string()),
            label: None,
        }],
        ..Default::default()
    };
    let report = validate_workflow(&graph, None);
    assert!(!report.valid);
    assert!(report
        .errors
        .iter()
        .any(|error| error.contains("true") && error.contains("false")));
}

#[test]
fn workflow_node_exit_when_verified_round_trips_through_serde() {
    let node = WorkflowNode {
        id: Some("execute".to_string()),
        kind: "stage".to_string(),
        exit_when_verified: true,
        ..Default::default()
    };
    let encoded = serde_json::to_value(&node).expect("serialize");
    assert_eq!(
        encoded.get("exit_when_verified"),
        Some(&serde_json::json!(true))
    );
    let decoded: WorkflowNode = serde_json::from_value(encoded).expect("deserialize");
    assert!(decoded.exit_when_verified);
}

#[test]
fn workflow_node_exit_when_verified_accepts_missing_field_for_backcompat() {
    let encoded = serde_json::json!({
        "id": "legacy_stage",
        "kind": "stage",
    });
    let decoded: WorkflowNode = serde_json::from_value(encoded).expect("deserialize");
    assert!(
        !decoded.exit_when_verified,
        "nodes serialized before this field was added must deserialize with the default"
    );
}

// --- Trusted-bridge scope for the runtime's own registered closures ---------
//
// The agent loop runs under an active execution policy. When the runtime
// invokes a closure IT registered (a reminder provider or a session hook) and
// that closure's body calls an app-provided bridged builtin, the call must be
// treated as a trusted bridge call rather than a model-issued tool call.
// Otherwise `enforce_current_policy_for_bridge_builtin` rejects it with
// "exceeds execution policy" and kills the turn — the regression these tests
// lock. Trust is narrowed to the runtime's own registered-closure seams, not
// the whole policy (see the negative control below).
