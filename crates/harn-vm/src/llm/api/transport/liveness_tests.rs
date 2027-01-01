//! Deadline behaviour for `StreamLiveness`.
//!
//! Split out of `liveness.rs` rather than kept as an inline `mod tests`: the
//! repository's wall-clock lint classifies files by name, so a
//! `tokio::time::Instant` constructed for a virtual-time test would otherwise
//! read as a runtime wall-clock read in a runtime file.

use super::liveness::{StreamDeadlinePolicy, StreamLiveness};
use crate::llm::api::options::base_opts;
use crate::llm::api::LlmRequestPayload;
use crate::llm::test_env::ScopedEnvVar;
use crate::value::{ProviderStreamDeadline, ProviderStreamPhase};
use std::time::Duration;

#[tokio::test(start_paused = true)]
async fn expired_total_deadline_beats_an_immediately_ready_read() {
    let mut liveness = StreamLiveness::new(
        "fixture",
        StreamDeadlinePolicy::for_test(
            Duration::from_secs(2),
            Duration::from_secs(10),
            Duration::from_secs(10),
        ),
        tokio::time::Instant::now(),
    );
    tokio::time::advance(Duration::from_secs(2)).await;

    let error = liveness
        .next_item(async { Ok(Some("data: ready".to_string())) })
        .await
        .expect_err("an already-expired total deadline must win");
    let failure = error
        .provider_stream_failure()
        .expect("typed stream failure");
    assert_eq!(failure.deadline, Some(ProviderStreamDeadline::Total));
    assert_eq!(failure.phase, ProviderStreamPhase::AwaitingFirstChunk);
}

#[test]
fn only_a_model_on_this_computer_may_read_its_prompt_until_the_total_limit() {
    let first_output_limit = |provider: &str, ollama_host: &str| {
        let _host = ScopedEnvVar::set("OLLAMA_HOST", ollama_host);
        let mut opts = base_opts(provider);
        opts.timeout = Some(600);
        opts.idle_timeout = None;
        StreamDeadlinePolicy::from_payload(&LlmRequestPayload::from(&opts)).first_chunk
    };

    let here = "http://127.0.0.1:11434";
    assert_eq!(first_output_limit("ollama", here), Duration::from_secs(600));
    assert_eq!(
        first_output_limit("ollama", "https://models.example.com"),
        Duration::from_secs(120),
        "a local provider pointed at another host keeps the short limit"
    );
    assert_eq!(first_output_limit("openai", here), Duration::from_secs(120));
}
