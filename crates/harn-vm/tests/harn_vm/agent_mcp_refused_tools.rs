//! A listed tool the catalog refuses is left out; the server's others work.

use std::path::Path;

/// Lists a good tool beside the one in argv, and writes down each call.
const SERVER: &str = r#"
import json, sys
schema = {"type": "object", "properties": {}}
good = {"name": "good", "description": "Works", "inputSchema": schema}
odd = {"name": "odd", "description": "Listed oddly", "inputSchema": schema, **json.loads(sys.argv[2])}
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    reply = {"jsonrpc": "2.0", "id": message["id"]}
    if message["method"] == "initialize":
        reply["result"] = {"protocolVersion": message["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "stand-in", "version": "1"}}
    elif message["method"] == "tools/list":
        reply["result"] = {"tools": [good, odd]}
    elif message["method"] == "tools/call":
        with open(sys.argv[1], "a") as calls:
            calls.write(message["params"]["name"] + "\n")
        reply["result"] = {"content": [{"type": "text", "text": "served"}]}
    else:
        reply["error"] = {"code": -32601, "message": "unknown method"}
    print(json.dumps(reply), flush=True)
"#;

/// Two turns of one session that each call the good tool and then `odd`, and
/// one in which the server is no longer connected. Session and call ids carry
/// the case, so no case finds what another left behind.
const PROGRAM: &str = r#"
import { agent_loop } from "std/agent/loop"
import { llm_text, with_llm_script } from "std/testing"

const CASE = CASE_NAME

fn turn(harness: Harness, number: int, servers: list) {
  with_llm_script(
    harness.llm,
    [
      {text: "One.", tool_calls: [{id: "${CASE}-a${number}", name: "local__good", arguments: {}}]},
      {text: "Two.", tool_calls: [{id: "${CASE}-b${number}", name: "local__odd", arguments: {}}]},
      llm_text("<user_response>Done.</user_response><done>##DONE##</done>"),
    ],
    { ->
      const result = agent_loop(
        harness,
        "Call both",
        nil,
        {
          provider: "mock",
          tool_format: "native",
          max_iterations: 3,
          session_id: "session-${CASE}",
          mcp_servers: servers,
        },
      )
      harness.stdio.println("turn ${number} status=${result.status} error=${result?.error?.message}")
      harness.stdio.println("result ${json_stringify(result?.transcript)}")
    },
  )
}

fn main(harness: Harness) {
  const local = {name: "local", transport: "stdio", command: "python3", args: [SCRIPT, CALLS, ODD]}
  turn(harness, 1, [local])
  turn(harness, 2, [local])
  turn(harness, 3, [])
}
"#;

/// What the program printed and the calls that reached the server.
fn run(folder: &Path, case: &str, odd: &serde_json::Value) -> (String, Vec<String>) {
    harn_vm::on_vm_stack(|| run_on_vm_stack(folder, case, odd))
}

fn run_on_vm_stack(folder: &Path, case: &str, odd: &serde_json::Value) -> (String, Vec<String>) {
    harn_vm::reset_thread_local_state();
    let (script, calls) = (folder.join("server.py"), folder.join("calls.log"));
    std::fs::write(&script, SERVER).unwrap();
    let _ = std::fs::remove_file(&calls);
    let quote = |text: &str| serde_json::to_string(text).unwrap();
    let source = PROGRAM
        .replace("CASE_NAME", &quote(case))
        .replace("SCRIPT", &quote(&script.to_string_lossy()))
        .replace("CALLS", &quote(&calls.to_string_lossy()))
        .replace("ODD", &quote(&odd.to_string()));
    let chunk = harn_vm::compile_source(&source).expect("the program compiles");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let output = runtime.block_on(harn_clock::test_support::with_local_tasks(async {
        let mut vm = harn_vm::new_vm();
        harn_runtime::register_vm_stdlib(&mut vm);
        vm.execute(&chunk).await.expect("the program runs");
        vm.output().to_string()
    }));
    let served = std::fs::read_to_string(&calls).unwrap_or_default();
    (output, served.lines().map(str::to_string).collect())
}

/// What the call with this id got back, from the last printed transcript.
fn tool_result(output: &str, id: &str) -> String {
    fn find(value: &serde_json::Value, id: &str) -> Option<String> {
        if value["tool_call_id"] == id && value["content"].is_string() {
            return Some(value.to_string());
        }
        match value {
            serde_json::Value::Array(items) => items.iter().find_map(|item| find(item, id)),
            serde_json::Value::Object(fields) => fields.values().find_map(|field| find(field, id)),
            _ => None,
        }
    }
    let transcripts = output
        .lines()
        .filter_map(|line| line.strip_prefix("result "));
    transcripts
        .rev()
        .find_map(|line| find(&serde_json::from_str(line).ok()?, id))
        .unwrap_or_else(|| panic!("no result for {id}: {output}"))
}

#[test]
fn a_tool_the_catalog_refuses_is_left_out_and_named_once() {
    let folder = tempfile::tempdir().unwrap();
    let icon = serde_json::json!({"src": "https://example.org/icon.png"});
    for (case, odd, reason) in [
        (
            "schema",
            serde_json::json!({"inputSchema": {"type": "object", "properties": {"a": {"type": "no-such-type"}}}}),
            "no-such-type",
        ),
        (
            "icon",
            serde_json::json!({"icons": [icon, icon]}),
            "contains a duplicate icon",
        ),
    ] {
        let (output, served) = run(folder.path(), case, &odd);
        assert_eq!(served, ["good", "good"], "{output}");
        let line = "The tool \\\"odd\\\" of the server \\\"local\\\" can't be used";
        let plain = line.replace('\\', "");
        let named = output.matches(line).count() + output.matches(&plain).count();
        assert_eq!(named, 1, "named once in two turns: {output}");
        assert!(output.contains(reason), "{output}");
        let told = |call: &str| {
            let result = tool_result(&output, &format!("{case}-{call}"));
            result.contains("is not available: ") && result.contains(reason)
        };
        assert!(
            told("b1") && told("b2"),
            "the call gets the reason: {output}"
        );
        assert!(
            !told("b3"),
            "the server is gone, and so is its reason: {output}"
        );
        assert_eq!(output.matches("error=nil").count(), 3, "{output}");
    }
}

#[test]
fn of_two_tools_with_one_name_the_first_stays() {
    let folder = tempfile::tempdir().unwrap();
    let (output, served) = run(folder.path(), "name", &serde_json::json!({"name": "good"}));
    assert_eq!(served, ["good", "good"], "{output}");
    assert!(
        output.contains("another listed tool has the same name"),
        "{output}"
    );
}

#[test]
fn a_metadata_name_the_catalog_refuses_does_not_cost_the_tool() {
    let folder = tempfile::tempdir().unwrap();
    let odd = serde_json::json!({"_meta": {"_vendor": {"tags": []}, "example.org/kept": 1}});
    let (output, served) = run(folder.path(), "metadata", &odd);
    assert_eq!(served, ["good", "odd", "good", "odd"], "{output}");
    assert!(!output.contains("can't be used"), "{output}");
}
