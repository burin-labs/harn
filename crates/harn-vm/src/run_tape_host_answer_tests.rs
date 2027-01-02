//! What a branch takes from the recording, and what it asks, about the machine.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::llm::capabilities::{self, CapabilityProbeStatus};
use crate::llm_config::RuntimeProviderEndpointOverrides;
use crate::orchestration::scope_llm_runtime_overrides_with_provider_endpoints as with_endpoints;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A local model server that reports its tool support once, and how often it
/// was asked.
fn model_server() -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    crate::runtime_stack::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.read(&mut [0; 4096]).unwrap();
        counted.fetch_add(1, Ordering::SeqCst);
        let body = r#"{"chat_template_caps":{"supports_tools":true,"supports_tool_calls":true}}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (format!("http://{address}"), hits)
}

/// An address nobody answers at.
fn closed_address() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

/// A branch takes the recorded answer of the check on a local model server,
/// also when the server is gone. A hosted provider is never checked.
#[test]
fn a_prefix_takes_the_local_model_check_from_the_recording() {
    let _lock = PROCESS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let tmp = replay_fixture();
    let (server, hits) = model_server();
    let endpoints = |measured: String| {
        let mut endpoints = RuntimeProviderEndpointOverrides::single("llamacpp", measured).unwrap();
        endpoints.insert("mlx", closed_address()).unwrap();
        endpoints
    };
    let probe = |provider: &'static str| capabilities::ensure_runtime_probe(provider, "m");
    {
        let _guard = record_full(tmp.path());
        let recorded = with_endpoints(None, None, endpoints(server), async {
            assert!(probe("llamacpp").await.unwrap());
            assert!(!probe("llamacpp").await.unwrap());
            assert!(probe("mlx").await.unwrap());
        });
        runtime().block_on(recorded);
        record_llm_call(&request("one"), &result("a", None));
    }
    let tape = std::fs::read_to_string(tmp.path().join(TAPE_FILE_NAME)).unwrap();
    assert!(tape.contains("capability_probe:llamacpp:m"));
    assert!(
        !tape.contains("127.0.0.1"),
        "a tape names no server address"
    );

    let replay = branch(tmp.path(), 1, tmp.path());
    let replayed = with_endpoints(None, None, endpoints(closed_address()), async {
        assert!(!probe("openai").await.unwrap());
        assert!(probe("llamacpp").await.unwrap());
        assert!(!probe("llamacpp").await.unwrap());
        assert!(probe("mlx").await.unwrap());
        let caps = capabilities::lookup("llamacpp", "m");
        assert!(caps.native_tools, "the recorded server could call tools");
        let status = |provider| {
            let caps = capabilities::lookup(provider, "m");
            caps.runtime_probe.map(|receipt| receipt.status)
        };
        assert_eq!(status("llamacpp"), Some(CapabilityProbeStatus::Measured));
        assert_eq!(status("mlx"), Some(CapabilityProbeStatus::Unavailable));
        // The recording never checked this model, so the branch can't know.
        capabilities::ensure_runtime_probe("ollama", "never-checked")
            .await
            .expect_err("a check the recording doesn't hold is refused");
    });
    runtime().block_on(replayed);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "only the recording asked");
    assert!(replay.finish().divergence.is_some());
}

/// A check that a tool makes is part of the tool's result. The tape doesn't
/// hold it separately, and a branch serves the tool without asking the server.
#[test]
fn a_model_check_inside_a_tool_is_served_with_the_tool() {
    use crate::llm::agent_host_primitives::tool_tape::run_recorded;

    let _lock = PROCESS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let tmp = replay_fixture();
    let (server, hits) = model_server();
    let args = serde_json::json!({});
    {
        let _guard = record_full(tmp.path());
        record_llm_call(&request("one"), &result("a", Some("t1")));
        let tool = run_recorded(begin_tool_call("t1", "write", &args, false), async {
            let found = capabilities::ensure_runtime_probe("llamacpp", "m").await?;
            Ok(VmValue::Bool(found))
        });
        let endpoint = RuntimeProviderEndpointOverrides::single("llamacpp", server).unwrap();
        let checked = runtime().block_on(with_endpoints(None, None, endpoint, tool));
        assert!(matches!(checked, Ok(VmValue::Bool(true))));
        record_llm_call(&request("two"), &result("b", None));
    }
    let tape = std::fs::read_to_string(tmp.path().join(TAPE_FILE_NAME)).unwrap();
    assert!(!tape.contains("capability_probe"));

    let replay = branch(tmp.path(), 1, tmp.path());
    serve_llm_call(&request("one")).unwrap().unwrap();
    let ToolServe::Served(outcome, ..) = serve_tool_call("t1", "write", &args) else {
        panic!("the branch stopped at the tool");
    };
    assert_eq!(outcome, ok(serde_json::json!(true)));
    assert!(replay.finish().divergence.is_none());
    assert_eq!(hits.load(Ordering::SeqCst), 1, "only the recording asked");
}

/// The program keeps the recorded folder names. The host is asked about the
/// working copy, and its answer comes back in the recorded names. Text that
/// mentions either folder passes unchanged both ways.
#[test]
fn a_moved_replay_asks_the_host_about_its_own_copy() {
    use crate::stdlib::host::{
        dispatch_host_operation, dispatch_host_tool_call, host_call_ready,
        install_host_call_bridge, HostCallBridge, HostCallDispatchFuture,
    };
    use crate::value::{DictMap, VmError};

    /// Answers with what it was asked.
    struct EchoBridge(Arc<Mutex<Vec<serde_json::Value>>>);
    impl EchoBridge {
        fn answer(&self, asked: &VmValue) -> Option<VmValue> {
            let json = crate::llm::vm_value_to_json(asked);
            self.0.lock().unwrap().push(json);
            Some(asked.clone())
        }
    }
    impl HostCallBridge for EchoBridge {
        fn dispatch<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            params: &'a DictMap,
        ) -> HostCallDispatchFuture<'a> {
            host_call_ready(Ok(self.answer(&VmValue::dict(params.clone()))))
        }
        fn call_tool(&self, _: &str, args: &VmValue) -> Result<Option<VmValue>, VmError> {
            Ok(self.answer(args))
        }
    }

    let _lock = PROCESS_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let recorded = replay_fixture();
    let copy = replay_fixture();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let _bridge = install_host_call_bridge(Arc::new(EchoBridge(asked.clone())));
    let folder = |fixture: &ReplayFixture| fixture.path().join("src").display().to_string();
    let text = format!("see {} and {}", folder(&recorded), folder(&copy));
    let question =
        |fixture: &ReplayFixture| serde_json::json!({"root": folder(fixture), "text": text});
    let args = crate::schema::json_to_vm_value(&question(&recorded));
    let ask = || async {
        let params = args.as_dict().unwrap();
        let answer = dispatch_host_operation("session", "workspace_trusted", params).await;
        crate::llm::vm_value_to_json(&answer.unwrap())
    };
    {
        let _guard = record_full(recorded.path());
        assert_eq!(runtime().block_on(ask()), question(&recorded));
        record_llm_call(&request("one"), &result("a", None));
    }
    let _branch = branch(recorded.path(), 1, copy.path());
    // In the prefix, and again once the branch runs live.
    assert_eq!(runtime().block_on(ask()), question(&recorded));
    serve_llm_call(&request("one")).unwrap().unwrap();
    assert!(serve_llm_call(&request("two")).is_none(), "now live");
    assert_eq!(runtime().block_on(ask()), question(&recorded));
    let tool = runtime().block_on(dispatch_host_tool_call("lsp.references", &args));
    assert_eq!(
        crate::llm::vm_value_to_json(&tool.unwrap()),
        question(&recorded)
    );

    let moved = question(&copy);
    assert_eq!(
        *asked.lock().unwrap(),
        [question(&recorded), moved.clone(), moved.clone(), moved]
    );
}
