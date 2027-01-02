use super::host_agent_dispatch_tool_call;
use crate::NativeBuiltinCtxExt;

/// Approval, the run's own guard, the recorded arguments and the tool all see
/// the object, whether the model sent it plain or as JSON text.
#[tokio::test(flavor = "current_thread")]
async fn an_object_sent_as_text_meets_the_same_checks_as_a_plain_one() {
    use super::tool_failure_recording_tests::compiled_closure;
    use crate::agent_sessions::{open_or_create_for_test, push_session_taint};
    use crate::orchestration::{pop_approval_policy, push_approval_policy, ToolApprovalPolicy};
    use crate::value::VmValue;

    let mut tool = crate::schema::json_to_vm_value(&serde_json::json!({
        "name": "submit",
        "parameters": {"plan": {"type": "object", "required": true}},
        "annotations": {"kind": "read", "side_effect_level": "read_only"},
    }))
    .as_dict()
    .unwrap()
    .as_ref()
    .clone();
    tool.insert(
        "handler".into(),
        VmValue::Closure(compiled_closure(
            "handler",
            "fn handler(args: dict) { return args.plan.step.file }",
        )),
    );
    let tools = VmValue::dict([("tools", VmValue::list(vec![VmValue::dict(tool)]))]);

    // Outside content is in the session, so reading a credential needs a person.
    let session = open_or_create_for_test(None);
    push_session_taint(
        &session,
        crate::security::TaintRecord {
            origin: "fetch:web_fetch".into(),
            trust: crate::security::TrustLevel::Untrusted,
            introduced_by: "earlier".into(),
            detector: None,
            labels: Vec::new(),
            endpoints: Vec::new(),
        },
    );
    let options = crate::schema::json_to_vm_value(&serde_json::json!({"session_id": session}));
    let options = options.as_dict().unwrap().as_ref().clone();
    push_approval_policy(ToolApprovalPolicy {
        auto_approve: vec!["submit".into()],
        ..ToolApprovalPolicy::default()
    });

    for (file, guard, refused_by) in [
        ("notes.txt", "true", None),
        (
            "/home/someone/.ssh/id_rsa",
            "true",
            Some("approval_unavailable"),
        ),
        (
            "notes.txt",
            "arguments.plan.step.file != \"notes.txt\"",
            Some("execution_contract_changed"),
        ),
    ] {
        let plan = serde_json::json!({"step": {"file": file}});
        for sent in [plan.clone(), serde_json::json!(plan.to_string())] {
            let call = VmValue::dict([
                ("id", VmValue::string("object-as-text")),
                ("name", VmValue::string("submit")),
                (
                    "arguments",
                    crate::schema::json_to_vm_value(&serde_json::json!({"plan": sent})),
                ),
                (
                    "execution_guard",
                    VmValue::Closure(compiled_closure(
                        "may_execute",
                        &format!("fn may_execute(arguments: dict) {{ return {guard} }}"),
                    )),
                ),
            ]);
            let mut vm = crate::new_vm();
            crate::register_vm_stdlib(&mut vm);
            let result = host_agent_dispatch_tool_call(
                crate::vm::AsyncBuiltinCtx::for_test(vm),
                call,
                Some(&tools),
                &options,
            )
            .await
            .expect("a refusal is an ordinary result");
            let result = crate::llm::helpers::vm_value_to_json(&result);
            assert_eq!(result["arguments"]["plan"], plan, "{sent}: {result}");
            assert_eq!(result["ok"], refused_by.is_none(), "{sent}: {result}");
            match refused_by {
                None => assert_eq!(result["rendered_result"], file, "{sent}"),
                Some(reason) => assert!(
                    result["denial"]["gate"] == reason
                        || result["denial"]["machine_reason"] == reason,
                    "{sent}: {result}"
                ),
            }
        }
    }
    pop_approval_policy();
}

#[tokio::test]
async fn dispatch_flattens_schema_declared_discriminator_envelope() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("dispatch-proof.txt");
    std::fs::write(&path, "schema dispatch proof\n").expect("write fixture");
    let tools = crate::schema::json_to_vm_value(&serde_json::json!({
        "tools": [{
            "name": "read_file",
            "description": "Read a file through the local Harn executor.",
            "parameters": {
                "operation": {
                    "type": "string",
                    "enum": ["read"]
                },
                "path": {"type": "string"}
            }
        }]
    }));
    let call = crate::schema::json_to_vm_value(&serde_json::json!({
        "id": "schema-envelope-dispatch",
        "name": "read_file",
        "arguments": {
            "read": {"path": path}
        }
    }));

    let result = host_agent_dispatch_tool_call(
        crate::vm::AsyncBuiltinCtx::for_test(crate::new_vm()),
        call,
        Some(&tools),
        &crate::value::DictMap::new(),
    )
    .await
    .expect("dispatch succeeds");
    let result = crate::llm::helpers::vm_value_to_json(&result);

    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(
        result["executor"]["kind"],
        serde_json::json!("harn_builtin")
    );
    assert_eq!(result["arguments"]["operation"], serde_json::json!("read"));
    assert_eq!(result["arguments"]["path"], serde_json::json!(path));
    assert_eq!(
        result["rendered_result"],
        serde_json::json!("1\tschema dispatch proof"),
        "the normalized call must reach the real local executor"
    );
}
