//! A server on this computer can pass a model's requests on to another host.
use super::super::inference_boundary::HOST_BOUNDARY_ENV;
use super::*;
use std::sync::{Arc, Mutex};

const MARKER: &str = "orchid-lantern";
const HERE: &str = r#"{"models":[{"name":"test-model:latest","capabilities":["completion"]}]}"#;
const ELSEWHERE: &str = r#"{"models":[{"name":"test-model:latest","remote_model":"test-model","remote_host":"https://models.example"}]}"#;

/// What a server does when it is asked for its version.
#[derive(Clone, Copy, Debug)]
enum Version {
    Answers(&'static str, &'static str),
    BreaksOff,
    NeverAnswers,
}

/// An Ollama server with this model list, and every model request it received.
/// Without a list, reading it fails while the rest of the server still answers.
pub(super) fn ollama(list: Option<&'static str>) -> (LlmStub, Arc<Mutex<Vec<String>>>) {
    server(Version::Answers("200 OK", r#"{"version":"0.0.0"}"#), list)
}

fn server(version: Version, list: Option<&'static str>) -> (LlmStub, Arc<Mutex<Vec<String>>>) {
    let mut unanswered = Vec::new();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let server = spawn_llm_stub_many("ollama with a model list", 12, move |_, stream| {
        use std::io::Write;
        let (headers, body) = read_http_request(stream);
        let path = headers.split_whitespace().nth(1).unwrap_or_default();
        let (status, answer) = match path {
            "/api/version" => match version {
                Version::Answers(status, answer) => (status, answer.to_string()),
                Version::BreaksOff => {
                    write!(stream, "HTTP/1.1 200 OK\r\ncontent-length: 99\r\n\r\n{{").unwrap();
                    return;
                }
                Version::NeverAnswers => {
                    // Keeps the connection open.
                    unanswered.push(stream.try_clone().unwrap());
                    return;
                }
            },
            "/api/tags" => match list {
                Some(list) => ("200 OK", list.to_string()),
                None => ("500 Internal Server Error", "{}".to_string()),
            },
            _ => {
                seen.lock().unwrap().push(body.to_string());
                let answer = if path == "/v1/chat/completions" {
                    r#"{"choices":[{"message":{"role":"assistant","content":"hello world"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#
                } else {
                    r#"{"message":{"role":"assistant","content":"hello world"},"response":"hello world","done":true,"prompt_eval_count":3,"eval_count":2}"#
                };
                ("200 OK", format!("{answer}\n"))
            }
        };
        write!(stream, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}", answer.len()).unwrap();
    });
    (server, requests)
}

fn boundary(reach: &str, training: bool) -> ScopedEnvVar {
    ScopedEnvVar::set(
        HOST_BOUNDARY_ENV,
        format!(r#"{{"reach":"{reach}","allow_training_discounts":{training}}}"#),
    )
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// One chat and one completion, each through this provider and address.
fn ask(provider: &str, model: &str) -> [Result<super::super::LlmResult, String>; 2] {
    let opts = super::super::LlmCallOptions {
        provider: provider.into(),
        model: model.into(),
        messages: vec![serde_json::json!({"role": "user", "content": MARKER})],
        max_tokens: 8,
        stream: false,
        ..Default::default()
    };
    let runtime = runtime();
    [
        runtime.block_on(vm_call_llm_full(&opts)),
        runtime.block_on(super::super::vm_call_completion_full(&opts, MARKER, None)),
    ]
    .map(|answer| answer.map_err(|error| error.to_string()))
}

#[test]
fn local_only_needs_proof_that_the_model_runs_on_this_computer() {
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    let _boundary = boundary("local_only", false);
    let unknown = "inference_boundary.model_location_unknown";
    for (list, model, refusal) in [
        (Some(HERE), "test-model", None),
        (Some(HERE), "test-model:latest", None),
        (
            Some(ELSEWHERE),
            "test-model",
            Some("inference_boundary.local_only"),
        ),
        (Some(HERE), "test", Some(unknown)),
        (
            Some(r#"{"models":[{"name":"test-model:8b-cloud"}]}"#),
            "test-model:8b-cloud",
            Some("inference_boundary.local_only"),
        ),
        (Some(r#"{"models":[]}"#), "test-model", Some(unknown)),
        (Some(r#"{"error":"later"}"#), "test-model", Some(unknown)),
        (None, "test-model", Some(unknown)),
    ] {
        // The same server answers both providers, and `localhost` is one more way to it.
        for provider in ["ollama", "local"] {
            for host in ["127.0.0.1", "localhost"] {
                let (server, requests) = ollama(list);
                let address = format!("http://{host}:{}", server.addr().port());
                let _ollama = ScopedEnvVar::set("OLLAMA_HOST", address.clone());
                let _local = ScopedEnvVar::set("LOCAL_LLM_BASE_URL", address);
                for answer in ask(provider, model) {
                    match (refusal, answer) {
                        (None, Ok(answer)) => assert_eq!(
                            answer.telemetry.inference_boundary_rule.as_deref(),
                            Some("inference_boundary.local_runtime")
                        ),
                        (Some(rule), Err(error)) => {
                            assert!(error.contains(rule), "{error}");
                            assert!(error.contains("Nothing was sent"), "{error}");
                            // This setting alone would not permit the model.
                            assert!(!error.contains("allow_training_discounts"), "{error}");
                        }
                        (_, answer) => panic!(
                            "{provider} {host} {model} {list:?}: {:?}",
                            answer.map(|answer| answer.text)
                        ),
                    }
                }
                let requests = requests.lock().unwrap();
                assert_eq!(
                    requests.len(),
                    if refusal.is_none() { 2 } else { 0 },
                    "{provider} {host} {model} {list:?}"
                );
                assert!(requests.iter().all(|request| request.contains(MARKER)));
            }
        }
    }
}

#[test]
fn only_a_server_that_clearly_is_not_ollama_counts_by_its_address() {
    use super::super::inference_boundary::TEST_READ_TIMEOUT;
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    let _boundary = boundary("local_only", false);
    for (version, sent) in [
        (
            Version::Answers("404 Not Found", "404 page not found"),
            true,
        ),
        (Version::Answers("405 Method Not Allowed", ""), true),
        (
            Version::Answers("200 OK", r#"{"error":"no such endpoint"}"#),
            true,
        ),
        (Version::Answers("200 OK", "<html></html>"), true),
        (Version::Answers("500 Internal Server Error", "{}"), false),
        (Version::Answers("503 Service Unavailable", ""), false),
        (Version::BreaksOff, false),
        (Version::NeverAnswers, false),
    ] {
        let (server, requests) = server(version, Some(ELSEWHERE));
        let _local = ScopedEnvVar::set("LOCAL_LLM_BASE_URL", format!("http://{}", server.addr()));
        let never = matches!(version, Version::NeverAnswers);
        TEST_READ_TIMEOUT.set(never.then(|| std::time::Duration::from_millis(200)));
        let answers = ask("local", "test-model");
        TEST_READ_TIMEOUT.set(None);
        for answer in answers {
            match answer {
                Ok(_) => assert!(sent, "{version:?}"),
                Err(error) => {
                    assert!(!sent, "{version:?}: {error}");
                    assert!(
                        error.contains("inference_boundary.model_location_unknown"),
                        "{error}"
                    );
                }
            }
        }
        let requests = requests.lock().unwrap().len();
        assert_eq!(requests, if sent { 2 } else { 0 }, "{version:?}");
    }
}

/// A gateway's "local" is the gateway's computer. That this computer's own
/// Ollama runs the same model says nothing about the gateway.
#[test]
fn a_gateways_local_route_is_not_this_computer() {
    use super::super::{inference_boundary::confirm_model_location, InferenceBoundary};
    use crate::llm::managed_supply::{
        capability_fingerprint, compatible_served_route, ManagedSupplyLogicalRoute,
        ManagedSupplyRequest, MANAGED_SUPPLY_VERSION,
    };
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    let (model, _) = crate::llm_config::model_catalog_entries()
        .into_iter()
        .find(|(id, row)| row.provider == "ollama" && !super::super::ollama::passed_on_by_name(id))
        .expect("a cataloged Ollama model");
    let list = serde_json::json!({"models": [{"name": crate::llm_config::wire_model_id(&model)}]});
    let (server, _) = ollama(Some(list.to_string().leak()));
    let _ollama = ScopedEnvVar::set("OLLAMA_HOST", format!("http://{}", server.addr()));
    let served = |reach: &str, training: bool| {
        let boundary: InferenceBoundary = serde_json::from_value(
            serde_json::json!({"reach": reach, "allow_training_discounts": training}),
        )
        .unwrap();
        compatible_served_route(
            &ManagedSupplyRequest {
                version: MANAGED_SUPPLY_VERSION,
                inference_boundary: boundary,
                logical_route: ManagedSupplyLogicalRoute {
                    provider: "ollama".into(),
                    model: model.clone(),
                    capability_fingerprint: capability_fingerprint("ollama", &model),
                },
            },
            "ollama",
            &model,
        )
        .map(|route| route.provider)
        .map_err(|error| error.code().to_string())
    };
    for asked in [false, true] {
        if asked {
            runtime()
                .block_on(confirm_model_location("ollama", &model))
                .unwrap();
        }
        let unknown = Err("inference_boundary.model_location_unknown".to_string());
        assert_eq!(served("local_only", false), unknown, "asked: {asked}");
        assert_eq!(served("any_hosted", false), unknown, "asked: {asked}");
        assert_eq!(served("any_hosted", true), Ok("ollama".into()));
    }
}

#[test]
fn a_model_replaced_by_a_remote_one_is_noticed_at_the_next_request() {
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    let _boundary = boundary("local_only", false);
    let lists = [HERE, ELSEWHERE, HERE];
    let mut read = 0;
    let server = spawn_llm_stub_many("changing model list", 12, move |_, stream| {
        use std::io::Write;
        let (headers, _) = read_http_request(stream);
        let answer = if headers.starts_with("GET /api/tags ") {
            read += 1;
            lists[read - 1].to_string()
        } else {
            r#"{"message":{"role":"assistant","content":"hi"},"done":true}"#.to_string() + "\n"
        };
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
            answer.len()
        )
        .unwrap();
    });
    let _ollama = ScopedEnvVar::set("OLLAMA_HOST", format!("http://{}", server.addr()));
    let mut opts = base_opts("ollama");
    opts.stream = false;
    let runtime = runtime();
    let sent = [(); 3].map(|()| runtime.block_on(vm_call_llm_full(&opts)).is_ok());
    assert_eq!(sent, [true, false, true]);
}

#[test]
fn the_persons_setting_decides_about_a_model_ollama_passes_on() {
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    for (reach, training, refusal) in [
        ("any_hosted", true, None),
        (
            "any_hosted",
            false,
            Some("inference_boundary.training_unknown"),
        ),
        (
            "hosted_open_weight",
            true,
            Some("inference_boundary.hosted_open_weight"),
        ),
    ] {
        let (server, requests) = ollama(Some(ELSEWHERE));
        let _ollama = ScopedEnvVar::set("OLLAMA_HOST", format!("http://{}", server.addr()));
        let _boundary = boundary(reach, training);
        for answer in ask("ollama", "test-model") {
            match (refusal, answer) {
                (None, Ok(answer)) => assert_eq!(
                    answer.telemetry.inference_boundary_rule.as_deref(),
                    Some("inference_boundary.any_hosted")
                ),
                (Some(rule), Err(error)) => {
                    assert!(error.contains(rule), "{error}");
                    assert!(
                        error.contains("Ollama runs test-model on another server"),
                        "{error}"
                    );
                    assert_eq!(
                        error.contains("allow_training_discounts"),
                        reach == "any_hosted"
                    );
                }
                (_, answer) => panic!("{reach} {training}: {:?}", answer.map(|a| a.text)),
            }
        }
        let sent = requests.lock().unwrap().len();
        assert_eq!(sent, if refusal.is_none() { 2 } else { 0 });
    }
}

#[test]
fn a_server_that_is_not_running_is_an_ordinary_connection_error() {
    let _guard = env_guard();
    let _allow = allow_stubbed_llm_transport();
    let _boundary = boundary("local_only", false);
    // Bound and released again, so nothing listens there.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let _ollama = ScopedEnvVar::set("OLLAMA_HOST", address.clone());
    let _local = ScopedEnvVar::set("LOCAL_LLM_BASE_URL", address);
    for provider in ["ollama", "local"] {
        for answer in ask(provider, "test-model") {
            let error = answer.map(|answer| answer.text).unwrap_err();
            assert!(error.contains("(connect)"), "{error}");
            assert!(!error.contains("inference_boundary"), "{error}");
        }
    }
}

#[test]
fn names_ollama_passes_on_follow_its_own_rule() {
    use super::super::ollama::passed_on_by_name;
    for name in [
        "m:cloud",
        "m:8b-cloud",
        "m:8B-Cloud",
        "m:8b:cloud",
        "host/m: cloud ",
    ] {
        assert!(passed_on_by_name(name), "{name}");
    }
    for name in [
        "m",
        "m-cloud",
        "cloud",
        "m:8b",
        "m:cloudy",
        "host:5000/m-cloud",
    ] {
        assert!(!passed_on_by_name(name), "{name}");
    }
}
