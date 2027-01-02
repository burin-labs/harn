//! Amazon Bedrock Runtime provider.
//!
//! Uses Bedrock's Converse API so Claude, Llama, Titan, Mistral, and other
//! Bedrock model IDs share one request shape. AWS's maintained credential
//! provider chain and SigV4 implementation own authentication.

use std::collections::BTreeMap;

#[cfg(feature = "cloud-aws")]
use aws_config::default_provider::credentials::DefaultCredentialsChain;

#[cfg(test)]
mod region_tests;
mod session_client;
#[cfg(feature = "cloud-aws")]
use aws_config::Region;
#[cfg(feature = "cloud-aws")]
use aws_credential_types::provider::ProvideCredentials;
use chrono::Utc;
use harn_builtin_macros::harn_builtin;

use crate::aws_sigv4::{sign as sign_sigv4_request, AwsSigV4Input};
use crate::llm::api::{DeltaSender, LlmRequestPayload, LlmRequestPayloadExt, LlmResult};
use crate::llm::provider::{LlmProvider, LlmProviderChat};
use crate::llm::providers::common::{
    apply_provider_overrides, maybe_emit_delta, request_text_content, vm_err,
};
use crate::llm::providers::schema_compat::{
    sanitize_schema_for_provider, SchemaCompatProfile, SchemaSurface,
};
use crate::llm::usage::{InputTokenBasis, PromptTokenCounts};
use crate::url_encoding::percent_encode_component;
use crate::value::{categorized_error, ErrorCategory, VmError, VmValue};

pub(crate) struct BedrockProvider;

/// Environment variables consulted (in order) when resolving the AWS
/// region for a Bedrock call, before falling back to the AWS profile
/// `config` file. Exposed so the catalog builtins can advertise which
/// knobs a region-aware `.harn` gateway may set, and so a routing-policy
/// chain link's `region` field documents the same vocabulary.
pub(crate) const BEDROCK_REGION_ENV_VARS: &[&str] =
    &["AWS_REGION", "AWS_DEFAULT_REGION", "BEDROCK_REGION"];

/// Best-effort region currently resolved from the environment/profile,
/// for catalog introspection. Returns `None` when nothing is configured
/// (the live call would then require an explicit `region` override or an
/// env var). Never errors — purely informational.
pub(crate) fn current_env_region() -> Option<String> {
    resolve_region(None).ok()
}

pub use crate::aws_sigv4::AwsSigV4Credentials as AwsCredentials;

impl BedrockProvider {
    pub(crate) fn build_request_body(request: &LlmRequestPayload) -> serde_json::Value {
        let mut messages = Vec::new();
        let mut system = Vec::new();
        if let Some(text) = request.system.as_deref() {
            if !text.is_empty() {
                system.push(serde_json::json!({ "text": text }));
            }
        }
        for message in &request.messages {
            match message.get("role").and_then(|value| value.as_str()) {
                Some("system") => {
                    let text = request_text_content(message);
                    if !text.is_empty() {
                        system.push(serde_json::json!({ "text": text }));
                    }
                }
                Some("tool") | Some("tool_result") => {
                    // A tool-result turn is a `user`-role message carrying a
                    // `toolResult` block. It never has provider-visible text, so
                    // the old text-only path dropped it entirely and broke the
                    // Converse alternation after the first tool call.
                    messages.push(bedrock_tool_result_message(message));
                }
                role => {
                    let role = if role == Some("assistant") {
                        "assistant"
                    } else {
                        "user"
                    };
                    let content = bedrock_content_blocks(message);
                    // Genuinely empty messages (no text, no tool blocks) are
                    // still skipped; a message that carries only tool_use/tool
                    // history is not, because `content` now includes those
                    // blocks.
                    if !content.is_empty() {
                        messages.push(serde_json::json!({
                            "role": role,
                            "content": content,
                        }));
                    }
                }
            }
        }
        if let Some(prefill) = request.prefill.as_deref() {
            if !prefill.is_empty() {
                messages.push(serde_json::json!({
                    "role": "assistant",
                    "content": [{ "text": prefill }],
                }));
            }
        }
        let mut body = serde_json::json!({ "messages": coalesce_consecutive_roles(messages) });
        if !system.is_empty() {
            body["system"] = serde_json::json!(system);
        }
        let mut inference = serde_json::Map::new();
        if request.max_tokens > 0 {
            inference.insert(
                "maxTokens".to_string(),
                serde_json::json!(request.max_tokens),
            );
        }
        if let Some(temp) = request.temperature {
            inference.insert("temperature".to_string(), serde_json::json!(temp));
        }
        if let Some(top_p) = request.top_p {
            inference.insert("topP".to_string(), serde_json::json!(top_p));
        }
        if let Some(stop) = request.stop.as_ref() {
            inference.insert("stopSequences".to_string(), serde_json::json!(stop));
        }
        if !inference.is_empty() {
            body["inferenceConfig"] = serde_json::Value::Object(inference);
        }
        strip_anthropic_sampling_params(&mut body, request);
        if let Some(tool_config) = bedrock_tool_config(
            &request.provider,
            &request.model,
            request.native_tools.as_deref(),
        ) {
            body["toolConfig"] = tool_config;
        }
        body
    }

    pub(crate) async fn chat_impl(
        &self,
        request: &LlmRequestPayload,
        delta_tx: Option<DeltaSender>,
    ) -> Result<LlmResult, VmError> {
        let region = resolve_live_region(request.region.as_deref()).await?;
        let path = format!(
            "/model/{}/converse",
            percent_encode_component(&request.model)
        );
        let base_url = bedrock_base_url(&region);
        let url = format!("{}{}", base_url.trim_end_matches('/'), path);
        let boundary =
            crate::llm::api::inference_boundary::effective_result(request.inference_boundary)
                .map_err(VmError::Runtime)?;
        let approved = crate::llm::api::inference_boundary::ApprovedWireRoute::capture(
            boundary,
            &request.provider,
            &url,
            &crate::llm_config::wire_model_id(&request.model),
        );
        let mut body = Self::build_request_body(request);
        apply_provider_overrides(&mut body, request.provider_overrides.as_ref());
        strip_anthropic_sampling_params(&mut body, request);
        // Converse does not lower through `DialectContract`, and its only
        // reasoning-bearing field arrives through provider overrides, so the
        // receipt is taken here — after overrides and the sampling strip —
        // rather than at the body builder, which never sets one.
        crate::llm::reasoning_receipt::record(
            &request.provider,
            &request.model,
            "bedrock_converse",
            &request.thinking,
            &["additionalModelRequestFields.thinking"],
            &body,
        );
        if let Some(approved) = &approved {
            approved.verify_url_model(&request.provider, &url, &request.model, &body)?;
        }
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|error| vm_err(format!("bedrock request serialization failed: {error}")))?;
        let credentials = resolve_bedrock_credentials(&region, &base_url).await?;
        let sign_headers =
            BTreeMap::from([("Content-Type".to_string(), "application/json".to_string())]);
        let signed = sign_sigv4_request(AwsSigV4Input {
            credentials: &credentials,
            method: "POST",
            url: &url,
            service: "bedrock",
            region: &region,
            headers: &sign_headers,
            body: &body_bytes,
            timestamp: Utc::now(),
        })
        .map_err(|error| vm_err(format!("bedrock request signing failed: {error}")))?;
        let mut req = crate::llm::blocking_client_for_base_url(&base_url, approved.as_ref())
            .post(url)
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(request.resolve_timeout()))
            .body(body_bytes);
        for (name, value) in signed.headers {
            req = req.header(name, value);
        }
        let response = req
            .send()
            .await
            .map_err(|error| crate::llm::api::reqwest_send_error("bedrock", "API", error))?;
        if !response.status().is_success() {
            return Err(crate::llm::api::err_for_non_success("bedrock", response).await);
        }
        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|error| vm_err(format!("bedrock response parse error: {error}")))?;
        let result = parse_bedrock_converse_response(&json, &request.model)?;
        maybe_emit_delta(delta_tx, &result.text);
        Ok(result)
    }
}

pub(crate) async fn resolve_bedrock_credentials(
    region: &str,
    base_url: &str,
) -> Result<AwsCredentials, VmError> {
    let audience = url::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .ok_or_else(|| vm_err("bedrock endpoint has no credential audience"))?;
    match crate::prepared_run::consume_provider_identity("bedrock", &audience, None, |material| {
        serde_json::from_slice::<BrokeredAwsCredentials>(material.as_ref())
            .map(AwsCredentials::from)
            .map_err(|_| {
                crate::prepared_run::IdentityBrokerError::new(
                    "bedrock_identity_malformed",
                    "brokered AWS identity is malformed",
                )
            })
    })
    .await
    .map_err(|error| vm_err(format!("bedrock prepared identity failed ({})", error.code)))?
    {
        Some(credentials) => Ok(credentials),
        None => resolve_aws_credentials(region).await,
    }
}

#[derive(serde::Deserialize)]
struct BrokeredAwsCredentials {
    access_key_id: String,
    secret_access_key: String,
    #[serde(default)]
    session_token: Option<String>,
}

impl From<BrokeredAwsCredentials> for AwsCredentials {
    fn from(credentials: BrokeredAwsCredentials) -> Self {
        Self {
            access_key_id: credentials.access_key_id,
            secret_access_key: credentials.secret_access_key,
            session_token: credentials.session_token,
        }
    }
}

fn strip_anthropic_sampling_params(body: &mut serde_json::Value, request: &LlmRequestPayload) {
    crate::llm::providers::anthropic::strip_unsupported_bedrock_converse_sampling_params(
        body,
        &request.model,
        &request.thinking,
        request.provider_contract_probe,
    );
}

impl LlmProvider for BedrockProvider {
    fn name(&self) -> &'static str {
        "bedrock"
    }
}

impl LlmProviderChat for BedrockProvider {
    fn chat<'a>(
        &'a self,
        request: &'a LlmRequestPayload,
        delta_tx: Option<DeltaSender>,
    ) -> crate::llm::provider::ProviderChatFuture<'a> {
        Box::pin(self.chat_impl(request, delta_tx))
    }
}

/// Build the Converse `content` block list for a `user`/`assistant` message.
///
/// Emits a text block for the message's provider-visible text, then a `toolUse`
/// block per tool call. Tool calls arrive in two internal dialects and both are
/// covered: Anthropic-native `tool_use` blocks inlined in `content` (how a
/// Claude-on-Bedrock assistant turn is recorded), and the OpenAI/Ollama-style
/// top-level `tool_calls` array (how a non-Claude Bedrock model records its
/// calls). Blocks the adapter can't represent (e.g. images) degrade to the old
/// text-flattening behavior — the block is dropped, but the rest of the message
/// (text + tool history) is preserved rather than the whole message vanishing.
fn bedrock_content_blocks(message: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut blocks = Vec::new();
    let content = crate::llm::content::provider_visible_content(&message["content"]);
    match &content {
        serde_json::Value::String(text) => {
            if !text.is_empty() {
                blocks.push(serde_json::json!({ "text": text }));
            }
        }
        serde_json::Value::Array(parts) => {
            for part in parts {
                if let Some(block) = bedrock_content_block_from_part(part) {
                    blocks.push(block);
                }
            }
        }
        serde_json::Value::Null => {}
        other => blocks.push(serde_json::json!({ "text": other.to_string() })),
    }
    if let Some(calls) = message.get("tool_calls").and_then(|value| value.as_array()) {
        for call in calls {
            if let Some(block) = bedrock_tool_use_block_from_call(call) {
                blocks.push(block);
            }
        }
    }
    blocks
}

/// Map one content-array part to a Converse block. Text parts become `text`
/// blocks; inline Anthropic `tool_use` blocks become `toolUse` blocks. Anything
/// else (images, audio) is not representable in this text+tools-only adapter and
/// returns `None` so the caller drops just that block.
fn bedrock_content_block_from_part(part: &serde_json::Value) -> Option<serde_json::Value> {
    if part.get("type").and_then(|value| value.as_str()) == Some("tool_use") {
        return bedrock_tool_use_block(
            part.get("id"),
            part.get("name"),
            part.get("input").cloned(),
        );
    }
    if let Some(text) = part.get("text").and_then(|value| value.as_str()) {
        return Some(serde_json::json!({ "text": text }));
    }
    None
}

/// Map an OpenAI/Ollama-style tool call (`{ id, function: { name, arguments } }`,
/// with a top-level `name`/`arguments` fallback) to a Converse `toolUse` block.
/// The OpenAI `arguments` field is a JSON *string*; Converse `input` is a JSON
/// *object*, so it is parsed (tolerating an already-object form, falling back to
/// an empty object on non-JSON). Returns `None` when no tool name is present.
fn bedrock_tool_use_block_from_call(call: &serde_json::Value) -> Option<serde_json::Value> {
    let function = call.get("function").unwrap_or(call);
    let input = match function.get("arguments") {
        Some(serde_json::Value::String(raw)) => {
            serde_json::from_str::<serde_json::Value>(raw).unwrap_or_else(|_| serde_json::json!({}))
        }
        Some(other) if other.is_object() => other.clone(),
        _ => call
            .get("arguments")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
    };
    bedrock_tool_use_block(
        call.get("id").or_else(|| function.get("id")),
        function.get("name").or_else(|| call.get("name")),
        Some(input),
    )
}

/// Assemble a Converse `toolUse` block from an id/name/input triple, defaulting a
/// missing id to the empty string and a missing/non-object input to `{}`.
/// Returns `None` when the name is missing or empty (a call with no name can't be
/// represented and would be rejected by Bedrock).
fn bedrock_tool_use_block(
    id: Option<&serde_json::Value>,
    name: Option<&serde_json::Value>,
    input: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let name = name
        .and_then(|value| value.as_str())
        .filter(|name| !name.is_empty())?;
    let id = id.and_then(|value| value.as_str()).unwrap_or("");
    let input = input
        .filter(|value| value.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    Some(serde_json::json!({
        "toolUse": {
            "toolUseId": id,
            "name": name,
            "input": input,
        }
    }))
}

/// Fold each run of consecutive same-role messages into one message carrying
/// the concatenated content blocks.
///
/// Converse rejects consecutive same-role turns, but a faithful transcript
/// produces them routinely. Parallel tool calls yield one `toolResult` message
/// per call and every one of them maps to a `user` turn, which is why Converse
/// specifies parallel results as several `toolResult` blocks inside a single
/// `user` message. A directive committed into durable history is likewise its
/// own `user` turn sitting ahead of the turn it precedes.
///
/// Coalescing runs after the prefill turn is appended so an assistant prefill
/// merges into a preceding assistant turn rather than 400ing beside it. A
/// message whose `content` is not a block array is left as its own turn instead
/// of being dropped, because losing a turn is worse than a request the provider
/// rejects loudly.
fn coalesce_consecutive_roles(messages: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    let mut folded: Vec<serde_json::Value> = Vec::with_capacity(messages.len());
    for message in messages {
        let merged = folded.last_mut().is_some_and(|last| {
            if last.get("role") != message.get("role") {
                return false;
            }
            let Some(incoming) = message.get("content").and_then(|value| value.as_array()) else {
                return false;
            };
            let Some(existing) = last
                .get_mut("content")
                .and_then(|value| value.as_array_mut())
            else {
                return false;
            };
            existing.extend(incoming.iter().cloned());
            true
        });
        if !merged {
            folded.push(message);
        }
    }
    folded
}

/// Build the `user`-role message that carries a tool result as a Converse
/// `toolResult` block. The internal tool-result id lives in `tool_call_id`
/// (OpenAI dialect) or `tool_use_id` (Anthropic dialect); the result payload is
/// the message `content`. A `status` is emitted only when the internal shape
/// distinguishes an error via `is_error`, so ordinary results stay minimal.
fn bedrock_tool_result_message(message: &serde_json::Value) -> serde_json::Value {
    let tool_use_id = message
        .get("tool_call_id")
        .or_else(|| message.get("tool_use_id"))
        .or_else(|| message.get("call_id"))
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let mut tool_result = serde_json::json!({
        "toolUseId": tool_use_id,
        "content": bedrock_tool_result_content(&message["content"]),
    });
    if let Some(is_error) = message.get("is_error").and_then(|value| value.as_bool()) {
        tool_result["status"] = serde_json::json!(if is_error { "error" } else { "success" });
    }
    serde_json::json!({
        "role": "user",
        "content": [{ "toolResult": tool_result }],
    })
}

/// Build the Converse `toolResult.content` list from a tool-result payload. A
/// plain string becomes a `text` block, a JSON object becomes a `json` block,
/// and an array is walked into `text` blocks (non-text parts, e.g. images,
/// degrade away). The list is always non-empty because Converse rejects an empty
/// `toolResult.content`.
fn bedrock_tool_result_content(content: &serde_json::Value) -> Vec<serde_json::Value> {
    let visible = crate::llm::content::provider_visible_content(content);
    let blocks = match &visible {
        serde_json::Value::String(text) => vec![serde_json::json!({ "text": text })],
        serde_json::Value::Object(_) => vec![serde_json::json!({ "json": visible.clone() })],
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(|value| value.as_str())
                    .map(|text| serde_json::json!({ "text": text }))
            })
            .collect(),
        serde_json::Value::Null => Vec::new(),
        other => vec![serde_json::json!({ "text": other.to_string() })],
    };
    if blocks.is_empty() {
        vec![serde_json::json!({ "text": "" })]
    } else {
        blocks
    }
}

fn bedrock_tool_config(
    provider: &str,
    model: &str,
    tools: Option<&[serde_json::Value]>,
) -> Option<serde_json::Value> {
    let mut specs = Vec::new();
    for tool in tools.unwrap_or_default() {
        let function = tool.get("function").unwrap_or(tool);
        let Some(name) = function.get("name").and_then(|value| value.as_str()) else {
            continue;
        };
        let mut spec = serde_json::json!({ "name": name });
        if let Some(description) = function.get("description") {
            spec["description"] = description.clone();
        }
        if let Some(schema) = function
            .get("parameters")
            .or_else(|| function.get("input_schema"))
        {
            let schema = sanitize_schema_for_provider(
                provider,
                model,
                SchemaCompatProfile::AnthropicStrict,
                SchemaSurface::ToolParameters,
                schema,
            );
            spec["inputSchema"] = serde_json::json!({ "json": schema });
        }
        specs.push(serde_json::json!({ "toolSpec": spec }));
    }
    (!specs.is_empty()).then(|| serde_json::json!({ "tools": specs }))
}

fn parse_bedrock_converse_response(
    json: &serde_json::Value,
    model: &str,
) -> Result<LlmResult, VmError> {
    if let Some(message) = json["message"].as_str() {
        return Err(vm_err(format!("bedrock API error: {message}")));
    }
    if let Some(message) = json["error"]["message"].as_str() {
        return Err(vm_err(format!("bedrock API error: {message}")));
    }
    let mut result = LlmResult::new("bedrock", model);
    if let Some(content) = json["output"]["message"]["content"].as_array() {
        for block in content {
            if let Some(text) = block.get("text").and_then(|value| value.as_str()) {
                result.text.push_str(text);
                result
                    .blocks
                    .push(crate::llm::providers::common::output_text_block(text));
            }
            if let Some(tool_use) = block.get("toolUse") {
                let id = tool_use
                    .get("toolUseId")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = tool_use
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                let input = tool_use
                    .get("input")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                result.tool_calls.push(serde_json::json!({
                    "id": id,
                    "name": name,
                    "arguments": input,
                }));
                result
                    .blocks
                    .push(crate::llm::providers::common::tool_call_block(
                        id, name, input,
                    ));
            }
        }
    }
    let reported_input_tokens = json["usage"]["inputTokens"].as_i64();
    result.output_tokens = json["usage"]["outputTokens"].as_i64().unwrap_or(0);
    let cache = crate::llm::usage::extract_cache_counts(&json["usage"])?;
    result = result.with_cache_counts(cache);
    // Converse counts only fresh input, including when the model is not Claude.
    // https://docs.aws.amazon.com/bedrock/latest/userguide/prompt-caching.html
    result.input_tokens = reported_input_tokens
        .map(|input| {
            PromptTokenCounts::from_reported(
                input,
                result.cache_read_tokens,
                result.cache_write_tokens,
                InputTokenBasis::Fresh,
            )
            .map(|counts| counts.total)
            .map_err(vm_err)
        })
        .transpose()?
        .unwrap_or(0);
    *result.telemetry =
        crate::llm::api::ProviderTelemetry::new(crate::llm::api::telemetry_source::BEDROCK_USAGE);
    result.telemetry.server_prompt_tokens = reported_input_tokens;
    result.telemetry.server_output_tokens = json["usage"]["outputTokens"].as_i64();
    result.stop_reason = json["stopReason"].as_str().map(str::to_string);
    Ok(result)
}

fn bedrock_base_url(region: &str) -> String {
    crate::stdlib::process::session_env_var("BEDROCK_BASE_URL")
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("https://bedrock-runtime.{region}.amazonaws.com"))
}

/// Resolve the immediately available region for synchronous catalog
/// introspection.
///
/// Live calls use the AWS SDK's async default region chain below, including
/// profile overrides, custom profile paths, and EC2 metadata. Catalog reads
/// retain this non-networking snapshot so introspection never blocks on IMDS.
fn resolve_region(override_region: Option<&str>) -> Result<String, VmError> {
    if let Some(region) = checked_region(REGION_OPTION, override_region)? {
        return Ok(region);
    }
    for env_name in BEDROCK_REGION_ENV_VARS {
        let value = crate::stdlib::process::session_env_var(env_name)?;
        if let Some(region) = checked_region(env_name, value.as_deref())? {
            return Ok(region);
        }
    }
    if implicit_discovery_allowed() {
        let value = read_aws_profile_value("config", &aws_profile_name(), "region");
        if let Some(region) = checked_region("the AWS profile", value.as_deref())? {
            return Ok(region);
        }
    }
    Err(region_unconfigured_error())
}

const REGION_OPTION: &str = "the `region` option";

/// The one place a region enters. It becomes part of the host name and of the
/// signature, so it must be a single lowercase host label. Blank means unset.
fn checked_region(source: &str, value: Option<&str>) -> Result<Option<String>, VmError> {
    let region = value.unwrap_or_default().trim();
    if region.is_empty() {
        return Ok(None);
    }
    let well_formed = region.len() <= 63
        && !region.starts_with('-')
        && !region.ends_with('-')
        && region
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    if !well_formed {
        return Err(categorized_error(
            format!(
                "AWS region from {source} is not valid; use lowercase letters, digits and hyphens, as in us-east-1"
            ),
            ErrorCategory::Environment,
        ));
    }
    Ok(Some(region.to_string()))
}

/// [`checked_region`] for the batch scripts, which build their own addresses.
#[harn_builtin(
    exposure = "stdlib_internal",
    sig = "__aws_region(source: string, value: string) -> string?",
    category = "llm.config"
)]
fn aws_region_builtin(args: &[VmValue], _out: &mut String) -> Result<VmValue, VmError> {
    let [VmValue::String(source), VmValue::String(value)] = args else {
        return Err(VmError::TypeError(
            "__aws_region expects a source and a value".to_string(),
        ));
    };
    let region = checked_region(source.as_str(), Some(value.as_str()))?;
    Ok(region.map_or(VmValue::Nil, VmValue::string))
}

/// A missing region is a host configuration gap, not a provider failure: no
/// request was sent and a retry cannot help.
fn region_unconfigured_error() -> VmError {
    categorized_error(
        "AWS region is not configured; set AWS_REGION, AWS_DEFAULT_REGION, or BEDROCK_REGION",
        ErrorCategory::Environment,
    )
}

/// No credential reached the signer, so the route cannot authenticate.
fn credentials_unavailable_error(message: impl Into<String>) -> VmError {
    categorized_error(message, ErrorCategory::Auth)
}

fn aws_profile_name() -> String {
    crate::stdlib::process::session_env_var("AWS_PROFILE")
        .ok()
        .flatten()
        .filter(|profile| !profile.trim().is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// Profile keys through which the AWS credential chain resolves a profile's
/// credential: static keys, an assumed role, an external process, SSO, or a
/// web identity token.
const AWS_PROFILE_CREDENTIAL_KEYS: &[&str] = &[
    "aws_access_key_id",
    "role_arn",
    "credential_process",
    "sso_session",
    "sso_start_url",
    "web_identity_token_file",
    "credential_source",
];

/// Whether a live Bedrock call could resolve a region and a credential,
/// answered without the network.
///
/// Mirrors the offline links of the chains `chat_impl` uses. Region: the
/// explicit variables, then the profile in the shared config file. Credentials:
/// a prepared identity, the environment key pair, a web identity token, a
/// container credential endpoint, or the profile in the shared config or
/// credentials file. Instance metadata is a network call and is not probed, so
/// a host whose only source is an instance role reads as unconfigured here
/// while its explicit calls still succeed.
pub(crate) fn offline_prerequisites() -> Result<(), super::PlatformPrerequisiteGap> {
    let prepared = crate::prepared_run::prepared_identity_declares_provider("bedrock");
    if resolve_region(None).is_err() {
        return Err(super::PlatformPrerequisiteGap::Region);
    }
    let credentials = match prepared {
        // Under a prepared lease the brokered identity is the only source.
        Some(declared) => declared,
        None => offline_credential_source_present(),
    };
    if credentials {
        Ok(())
    } else {
        Err(super::PlatformPrerequisiteGap::Credentials)
    }
}

fn offline_credential_source_present() -> bool {
    let set = |name: &str| {
        crate::stdlib::process::session_env_var(name)
            .ok()
            .flatten()
            .is_some_and(|value| !value.trim().is_empty())
    };
    if set("AWS_ACCESS_KEY_ID") && set("AWS_SECRET_ACCESS_KEY") {
        return true;
    }
    // Without implicit discovery the live path reads only the key pair.
    if !implicit_discovery_allowed() {
        return false;
    }
    if (set("AWS_WEB_IDENTITY_TOKEN_FILE") && set("AWS_ROLE_ARN"))
        || set("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI")
        || set("AWS_CONTAINER_CREDENTIALS_FULL_URI")
    {
        return true;
    }
    let profile = aws_profile_name();
    AWS_PROFILE_CREDENTIAL_KEYS.iter().any(|key| {
        read_aws_profile_value("credentials", &profile, key).is_some()
            || read_aws_profile_value("config", &profile, key).is_some()
    })
}

pub(crate) async fn resolve_live_region(override_region: Option<&str>) -> Result<String, VmError> {
    if let Some(region) = checked_region(REGION_OPTION, override_region)? {
        return Ok(region);
    }
    let value = crate::stdlib::process::session_env_var("BEDROCK_REGION")?;
    if let Some(region) = checked_region("BEDROCK_REGION", value.as_deref())? {
        return Ok(region);
    }
    if !implicit_discovery_allowed() {
        return resolve_region(None);
    }
    #[cfg(feature = "cloud-aws")]
    {
        let region = aws_config::default_provider::region::DefaultRegionChain::builder()
            .configure(&session_client::provider_config())
            .build()
            .region()
            .await;
        return checked_region(
            "the AWS environment or profile",
            region.as_ref().map(Region::as_ref),
        )?
        .ok_or_else(region_unconfigured_error);
    }
    #[cfg(not(feature = "cloud-aws"))]
    resolve_region(None)
}

#[cfg(feature = "cloud-aws")]
pub(crate) async fn resolve_aws_credentials(region: &str) -> Result<AwsCredentials, VmError> {
    if !implicit_discovery_allowed() {
        const NOT_GRANTED: &str = "AWS credentials are not granted to this session; grant AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY or use the inherited environment policy";
        let access_key_id = crate::stdlib::process::session_env_var("AWS_ACCESS_KEY_ID")?
            .ok_or_else(|| credentials_unavailable_error(NOT_GRANTED))?;
        let secret_access_key = crate::stdlib::process::session_env_var("AWS_SECRET_ACCESS_KEY")?
            .ok_or_else(|| credentials_unavailable_error(NOT_GRANTED))?;
        let session_token =
            session_client::session_token(&crate::stdlib::process::session_env_var)?;
        return Ok(AwsCredentials {
            access_key_id,
            secret_access_key,
            session_token,
        });
    }
    let provider = DefaultCredentialsChain::builder()
        .configure(session_client::provider_config())
        .region(Region::new(region.to_string()))
        .build()
        .await;
    let credentials = provider.provide_credentials().await.map_err(|error| {
        credentials_unavailable_error(format!(
            "AWS credential provider chain could not load credentials: {error}"
        ))
    })?;
    Ok(AwsCredentials {
        access_key_id: credentials.access_key_id().to_string(),
        secret_access_key: credentials.secret_access_key().to_string(),
        session_token: credentials.session_token().map(str::to_string),
    })
}

#[cfg(not(feature = "cloud-aws"))]
pub(crate) async fn resolve_aws_credentials(_region: &str) -> Result<AwsCredentials, VmError> {
    const NEEDS_FEATURE: &str = "AWS credentials require the harn-vm `cloud-aws` feature";
    let access_key_id = crate::stdlib::process::session_env_var("AWS_ACCESS_KEY_ID")?
        .ok_or_else(|| credentials_unavailable_error(NEEDS_FEATURE))?;
    let secret_access_key = crate::stdlib::process::session_env_var("AWS_SECRET_ACCESS_KEY")?
        .ok_or_else(|| credentials_unavailable_error(NEEDS_FEATURE))?;
    let session_token = session_client::session_token(&crate::stdlib::process::session_env_var)?;
    Ok(AwsCredentials {
        access_key_id,
        secret_access_key,
        session_token,
    })
}

fn implicit_discovery_allowed() -> bool {
    crate::stdlib::process::current_session_environment()
        .is_none_or(|environment| environment.allows_implicit_discovery())
}

/// Read one key from the AWS shared config or credentials file, honoring the
/// same `AWS_CONFIG_FILE` / `AWS_SHARED_CREDENTIALS_FILE` overrides the SDK
/// chain reads, so a status answer and a live call consult the same file.
fn read_aws_profile_value(file_kind: &str, profile: &str, key: &str) -> Option<String> {
    let (override_env, default_name) = match file_kind {
        "credentials" => ("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
        "config" => ("AWS_CONFIG_FILE", "config"),
        _ => return None,
    };
    let home = crate::user_dirs::home_dir();
    let path = match crate::stdlib::process::session_env_var(override_env)
        .ok()
        .flatten()
        .filter(|value| !value.trim().is_empty())
    {
        Some(raw) => match raw.strip_prefix("~/") {
            Some(rest) => home?.join(rest),
            None => std::path::PathBuf::from(raw),
        },
        None => home?.join(".aws").join(default_name),
    };
    let text = std::fs::read_to_string(path).ok()?;
    let profile_section = if file_kind == "config" && profile != "default" {
        format!("profile {profile}")
    } else {
        profile.to_string()
    };
    parse_ini_value(&text, &profile_section, key)
}

fn parse_ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            in_section = name == section;
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((candidate, value)) = line.split_once('=') else {
            continue;
        };
        if candidate.trim() == key {
            return Some(value.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aws_sigv4::AwsSigV4Input;
    use crate::llm::api::{LlmRequestPayload, ThinkingConfig};
    use crate::llm::test_env::ScopedEnvVar;
    use chrono::TimeZone;
    use serde_json::json;

    #[cfg(feature = "cloud-aws")]
    #[cfg(feature = "cloud-aws")]
    #[cfg(feature = "cloud-aws")]
    #[test]
    fn converse_body_maps_messages_system_inference_and_tools() {
        let body = BedrockProvider::build_request_body(&base_request());
        assert_eq!(body["system"][0]["text"], "be brief");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][0]["text"], "hello");
        assert_eq!(body["inferenceConfig"]["maxTokens"], 32);
        assert_eq!(body["inferenceConfig"]["temperature"], json!(0.1));
        assert_eq!(body["inferenceConfig"]["topP"], json!(0.9));
        assert_eq!(
            body["toolConfig"]["tools"][0]["toolSpec"]["inputSchema"]["json"]["type"],
            "object"
        );
        let schema = &body["toolConfig"]["tools"][0]["toolSpec"]["inputSchema"]["json"];
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"]["query"].get("pattern").is_none());
        assert!(schema["properties"]["query"].get("default").is_none());
    }

    #[test]
    fn converse_body_round_trips_assistant_tool_use_and_tool_result() {
        // Anthropic-native dialect (Claude on Bedrock): the assistant turn
        // records its call as an inline `tool_use` content block, and the result
        // comes back as a top-level `role:"tool_result"` message. Before the fix
        // both were dropped (no provider-visible text), producing consecutive
        // user turns that Bedrock 400s on.
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "look it up"}),
            json!({"role": "assistant", "content": [
                {"type": "text", "text": "on it"},
                {"type": "tool_use", "id": "t1", "name": "lookup", "input": {"q": "x"}}
            ]}),
            json!({"role": "tool_result", "tool_use_id": "t1", "content": "found it"}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][0]["text"], "on it");
        assert_eq!(messages[1]["content"][1]["toolUse"]["toolUseId"], "t1");
        assert_eq!(messages[1]["content"][1]["toolUse"]["name"], "lookup");
        assert_eq!(messages[1]["content"][1]["toolUse"]["input"]["q"], "x");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"][0]["toolResult"]["toolUseId"], "t1");
        assert_eq!(
            messages[2]["content"][0]["toolResult"]["content"][0]["text"],
            "found it"
        );
        // Roles alternate user/assistant/user — no consecutive same-role turns.
        assert_ne!(messages[0]["role"], messages[1]["role"]);
        assert_ne!(messages[1]["role"], messages[2]["role"]);
    }

    /// A parallel tool call produces one tool-result message per call, and each
    /// maps to a `user` turn. Converse rejects consecutive same-role turns, so
    /// the whole fan-out has to arrive as several `toolResult` blocks inside one
    /// `user` message. This is the tape that 400s without coalescing.
    #[test]
    fn converse_body_coalesces_parallel_tool_results_into_one_user_turn() {
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "compare both files"}),
            json!({"role": "assistant", "content": [
                {"type": "text", "text": "reading both"},
                {"type": "tool_use", "id": "t1", "name": "read", "input": {"path": "a"}},
                {"type": "tool_use", "id": "t2", "name": "read", "input": {"path": "b"}}
            ]}),
            json!({"role": "tool_result", "tool_use_id": "t1", "content": "alpha"}),
            json!({"role": "tool_result", "tool_use_id": "t2", "content": "beta"}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        // Four internal turns collapse to three Converse turns.
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["role"], "user");
        let results = messages[2]["content"].as_array().expect("content blocks");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["toolResult"]["toolUseId"], "t1");
        assert_eq!(results[0]["toolResult"]["content"][0]["text"], "alpha");
        assert_eq!(results[1]["toolResult"]["toolUseId"], "t2");
        assert_eq!(results[1]["toolResult"]["content"][0]["text"], "beta");
        // Both results survive: coalescing must not drop the trailing turn.
        assert_ne!(messages[1]["role"], messages[2]["role"]);
    }

    /// Directives are committed into durable history as their own `user` turn,
    /// so an append-only transcript routinely puts a directive turn directly
    /// ahead of the user turn it precedes. Converse 400s on that pair unless the
    /// adapter folds it, and the directive text must survive the fold.
    #[test]
    fn converse_body_coalesces_a_committed_directive_ahead_of_its_user_turn() {
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "<context-directives>\nre-read the file\n</context-directives>"}),
            json!({"role": "user", "content": "now edit it"}),
            json!({"role": "assistant", "content": "done"}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "user");
        let blocks = messages[0]["content"].as_array().expect("content blocks");
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0]["text"]
            .as_str()
            .expect("directive text")
            .contains("context-directives"));
        assert_eq!(blocks[1]["text"], "now edit it");
        assert_eq!(messages[1]["role"], "assistant");
    }

    /// An assistant prefill lands after the transcript, so it must fold into a
    /// trailing assistant turn rather than sit beside it as a second one.
    #[test]
    fn converse_body_coalesces_an_assistant_prefill_into_a_trailing_assistant_turn() {
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "thinking"}),
        ];
        request.prefill = Some("{\"answer\":".to_string());

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1]["role"], "assistant");
        let blocks = messages[1]["content"].as_array().expect("content blocks");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["text"], "thinking");
        assert_eq!(blocks[1]["text"], "{\"answer\":");
    }

    #[test]
    fn converse_body_maps_openai_dialect_tool_calls_and_tool_role() {
        // Non-Claude Bedrock model dialect: assistant carries a top-level
        // `tool_calls` array (arguments as a JSON string) and the result is a
        // top-level `role:"tool"` message keyed by `tool_call_id`.
        let mut request = base_request();
        request.model = "meta.llama3-70b-instruct-v1:0".to_string();
        request.messages = vec![
            json!({"role": "user", "content": "look it up"}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "call_1", "type": "function",
                 "function": {"name": "lookup", "arguments": "{\"q\":\"x\"}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_1", "name": "lookup",
                   "content": "boom", "is_error": true}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 3);
        // Empty assistant text yields a tool_use-only content list (no stray
        // empty text block).
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"].as_array().map(Vec::len), Some(1));
        assert_eq!(messages[1]["content"][0]["toolUse"]["toolUseId"], "call_1");
        assert_eq!(messages[1]["content"][0]["toolUse"]["name"], "lookup");
        assert_eq!(messages[1]["content"][0]["toolUse"]["input"]["q"], "x");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(
            messages[2]["content"][0]["toolResult"]["toolUseId"],
            "call_1"
        );
        assert_eq!(
            messages[2]["content"][0]["toolResult"]["content"][0]["text"],
            "boom"
        );
        assert_eq!(messages[2]["content"][0]["toolResult"]["status"], "error");
    }

    #[test]
    fn converse_body_preserves_plain_text_conversation() {
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": "hello there"}),
            json!({"role": "user", "content": "thanks"}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"][0]["text"], "hi");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][0]["text"], "hello there");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"][0]["text"], "thanks");
        // No stray toolUse/toolResult blocks in a plain conversation.
        assert!(messages[1]["content"][0].get("toolUse").is_none());
    }

    #[test]
    fn converse_body_emits_both_text_and_tool_use_for_mixed_assistant() {
        let mut request = base_request();
        request.messages = vec![json!({
            "role": "assistant",
            "content": "let me check",
            "tool_calls": [
                {"id": "call_1", "type": "function",
                 "function": {"name": "lookup", "arguments": "{\"q\":\"x\"}"}}
            ]
        })];

        let body = BedrockProvider::build_request_body(&request);
        let content = body["messages"][0]["content"].as_array().expect("content");

        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["text"], "let me check");
        assert_eq!(content[1]["toolUse"]["name"], "lookup");
        assert_eq!(content[1]["toolUse"]["input"]["q"], "x");
    }

    #[test]
    fn converse_body_skips_genuinely_empty_messages() {
        let mut request = base_request();
        request.messages = vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "assistant", "content": ""}),
        ];

        let body = BedrockProvider::build_request_body(&request);
        let messages = body["messages"].as_array().expect("messages");

        // The empty assistant message (no text, no tool blocks) is dropped.
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"][0]["text"], "hi");
    }

    #[test]
    fn claude_47_converse_body_strips_sampling_params() {
        let mut request = base_request();
        request.model = "anthropic.claude-opus-4-7-v1:0".to_string();

        let body = BedrockProvider::build_request_body(&request);

        assert_eq!(body["inferenceConfig"]["maxTokens"], 32);
        assert!(body["inferenceConfig"].get("temperature").is_none());
        assert!(body["inferenceConfig"].get("topP").is_none());
    }

    #[test]
    fn non_claude_converse_body_preserves_sampling_params() {
        let mut request = base_request();
        request.model = "meta.llama3-70b-instruct-v1:0".to_string();
        request.thinking = ThinkingConfig::Enabled {
            budget_tokens: Some(1024),
        };

        let body = BedrockProvider::build_request_body(&request);

        assert_eq!(body["inferenceConfig"]["temperature"], json!(0.1));
        assert_eq!(body["inferenceConfig"]["topP"], json!(0.9));
    }

    #[test]
    fn claude_converse_override_thinking_strips_reinserted_sampling_params() {
        let mut request = base_request();
        request.model = "anthropic.claude-sonnet-4-6-v1:0".to_string();
        request.temperature = None;
        request.top_p = None;
        request.provider_overrides = Some(json!({
            "inferenceConfig": {
                "maxTokens": 32,
                "temperature": 0.0,
                "topP": 0.9,
                "topK": 20
            },
            "additionalModelRequestFields": {
                "thinking": {"type": "enabled", "budget_tokens": 1024}
            }
        }));

        let mut body = BedrockProvider::build_request_body(&request);
        apply_provider_overrides(&mut body, request.provider_overrides.as_ref());
        strip_anthropic_sampling_params(&mut body, &request);

        assert_eq!(body["inferenceConfig"]["maxTokens"], 32);
        assert!(body["inferenceConfig"].get("temperature").is_none());
        assert!(body["inferenceConfig"].get("topP").is_none());
        assert!(body["inferenceConfig"].get("topK").is_none());
        assert_eq!(
            body["additionalModelRequestFields"]["thinking"],
            json!({"type": "enabled", "budget_tokens": 1024})
        );
    }

    #[test]
    fn sigv4_signs_bedrock_request_with_session_token() {
        let credentials = AwsCredentials {
            access_key_id: "AKIDEXAMPLE".to_string(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_string(),
            session_token: Some("session".to_string()),
        };
        let headers =
            BTreeMap::from([("Content-Type".to_string(), "application/json".to_string())]);
        let signed = sign_sigv4_request(AwsSigV4Input {
            credentials: &credentials,
            method: "POST",
            url: "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-3-5-sonnet-20240620-v1%3A0/converse",
            service: "bedrock",
            region: "us-east-1",
            headers: &headers,
            body: br#"{"messages":[]}"#,
            timestamp: Utc.with_ymd_and_hms(2026, 4, 29, 12, 0, 0).unwrap(),
        })
        .expect("signature");
        assert_eq!(signed.amz_date, "20260429T120000Z");
        assert_eq!(signed.security_token.as_deref(), Some("session"));
        assert!(signed
            .authorization
            .contains("Credential=AKIDEXAMPLE/20260429/us-east-1/bedrock/aws4_request"));
        assert!(signed.authorization.contains(
            "SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token"
        ));
    }

    #[cfg(feature = "cloud-aws")]
    #[test]
    fn default_credential_chain_resolves_environment_without_network() {
        let _guard = crate::llm::env_guard();
        assert!(
            implicit_discovery_allowed(),
            "the test must reach DefaultCredentialsChain, not the session-grant fast path"
        );

        let empty_aws_home = tempfile::tempdir().expect("empty AWS config directory");
        let config_path = empty_aws_home.path().join("config");
        let credentials_path = empty_aws_home.path().join("credentials");
        let _access_key = ScopedEnvVar::set("AWS_ACCESS_KEY_ID", "fake-access-key");
        let _secret_key = ScopedEnvVar::set("AWS_SECRET_ACCESS_KEY", "fake-secret-key");
        let _session_token = ScopedEnvVar::set("AWS_SESSION_TOKEN", "fake-session-token");
        let _legacy_session_token = ScopedEnvVar::remove("AWS_SECURITY_TOKEN");
        let _credential_expiration = ScopedEnvVar::remove("AWS_CREDENTIAL_EXPIRATION");
        let _profile = ScopedEnvVar::remove("AWS_PROFILE");
        let _config = ScopedEnvVar::set("AWS_CONFIG_FILE", config_path.as_os_str());
        let _credentials =
            ScopedEnvVar::set("AWS_SHARED_CREDENTIALS_FILE", credentials_path.as_os_str());
        let _web_identity_token = ScopedEnvVar::remove("AWS_WEB_IDENTITY_TOKEN_FILE");
        let _role_arn = ScopedEnvVar::remove("AWS_ROLE_ARN");
        let _role_session_name = ScopedEnvVar::remove("AWS_ROLE_SESSION_NAME");
        let _container_relative = ScopedEnvVar::remove("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI");
        let _container_full = ScopedEnvVar::remove("AWS_CONTAINER_CREDENTIALS_FULL_URI");
        let _container_token = ScopedEnvVar::remove("AWS_CONTAINER_AUTHORIZATION_TOKEN");
        let _container_token_file = ScopedEnvVar::remove("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE");
        let _metadata_disabled = ScopedEnvVar::set("AWS_EC2_METADATA_DISABLED", "true");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("current-thread Tokio runtime");
        let credentials: AwsCredentials = runtime
            .block_on(resolve_aws_credentials("us-east-1"))
            .expect("environment credentials should resolve without another provider");

        assert_eq!(credentials.access_key_id, "fake-access-key");
        assert_eq!(credentials.secret_access_key, "fake-secret-key");
        assert_eq!(
            credentials.session_token.as_deref(),
            Some("fake-session-token")
        );
    }

    #[test]
    fn parse_converse_response_extracts_text_tools_and_usage() {
        let json = json!({
            "output": {"message": {"content": [
                {"text": "hello"},
                {"toolUse": {"toolUseId": "t1", "name": "lookup", "input": {"q": "x"}}}
            ]}},
            "usage": {"inputTokens": 2, "outputTokens": 3},
            "stopReason": "tool_use"
        });
        let result = parse_bedrock_converse_response(&json, "meta.llama3-70b-instruct-v1:0")
            .expect("result");
        assert_eq!(result.text, "hello");
        assert_eq!(result.input_tokens, 2);
        assert_eq!(result.output_tokens, 3);
        assert_eq!(result.tool_calls[0]["name"], "lookup");
    }

    #[test]
    fn parse_converse_response_surfaces_prompt_cache_tokens() {
        let json = json!({
            "output": {"message": {"content": [{"text": "hi"}]}},
            "usage": {
                "inputTokens": 5,
                "outputTokens": 7,
                "cacheReadInputTokens": 11,
                "cacheWriteInputTokens": 13
            },
            "stopReason": "end_turn"
        });
        let result = parse_bedrock_converse_response(&json, "anthropic.claude-3-5-sonnet-v2:0")
            .expect("result");
        assert_eq!(result.input_tokens, 29);
        assert_eq!(result.telemetry.server_prompt_tokens, Some(5));
        assert_eq!(result.output_tokens, 7);
        assert_eq!(result.cache_read_tokens, 11);
        assert_eq!(result.cache_write_tokens, 13);
        assert!(result.cache_counts_reported);
    }

    #[test]
    fn parse_converse_response_without_cache_counters_leaves_them_unreported() {
        let json = json!({
            "output": {"message": {"content": [{"text": "hi"}]}},
            "usage": {"inputTokens": 5, "outputTokens": 7},
            "stopReason": "end_turn"
        });
        let result = parse_bedrock_converse_response(&json, "anthropic.claude-3-5-sonnet-v2:0")
            .expect("result");
        assert!(!result.cache_counts_reported);
        assert_eq!(result.cache_read_tokens, 0);
    }

    #[test]
    fn converse_prompt_total_does_not_depend_on_cache_being_larger_than_fresh_input() {
        let json = json!({
            "output": {"message": {"content": [{"text": "hi"}]}},
            "usage": {"inputTokens": 6000, "outputTokens": 8, "cacheReadInputTokens": 5000, "cacheWriteInputTokens": 100},
            "stopReason": "end_turn"
        });
        let result =
            parse_bedrock_converse_response(&json, "anthropic.claude-3-5-sonnet-v2:0").unwrap();
        assert_eq!(result.input_tokens, 11100);
        assert_eq!(result.telemetry.server_prompt_tokens, Some(6000));
    }

    #[test]
    fn explicit_region_override_wins_over_env() {
        // The override path returns before touching the environment, so
        // this is deterministic regardless of ambient AWS_* vars.
        assert_eq!(
            resolve_region(Some("eu-west-1")).expect("override region"),
            "eu-west-1"
        );
        // Surrounding whitespace is trimmed.
        assert_eq!(
            resolve_region(Some("  ap-southeast-2  ")).expect("trimmed region"),
            "ap-southeast-2"
        );
    }

    #[tokio::test]
    async fn live_region_uses_explicit_override_without_provider_lookup() {
        assert_eq!(
            resolve_live_region(Some("  eu-central-1  "))
                .await
                .expect("explicit region"),
            "eu-central-1"
        );
    }

    #[test]
    fn blank_region_override_falls_back_to_env() {
        let _guard = crate::llm::env_guard();
        let saved: Vec<(&str, Option<String>)> = BEDROCK_REGION_ENV_VARS
            .iter()
            .map(|name| (*name, std::env::var(name).ok()))
            .collect();
        for name in BEDROCK_REGION_ENV_VARS {
            std::env::remove_var(name);
        }
        std::env::set_var("AWS_REGION", "us-east-2");

        // A `None` override falls through to the env chain...
        assert_eq!(resolve_region(None).expect("env region"), "us-east-2");
        // ...as does a blank/whitespace override (so an empty chain-link
        // `region: ""` doesn't accidentally pin an invalid region).
        assert_eq!(
            resolve_region(Some("   ")).expect("env region"),
            "us-east-2"
        );

        for (name, value) in saved {
            match value {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
    }

    #[test]
    fn ini_parser_reads_profile_values() {
        let text = r"
[default]
aws_access_key_id = default-key

[dev]
aws_secret_access_key = dev-secret
";
        assert_eq!(
            parse_ini_value(text, "dev", "aws_secret_access_key").as_deref(),
            Some("dev-secret")
        );
    }

    fn base_request() -> LlmRequestPayload {
        LlmRequestPayload {
            provider: "bedrock".to_string(),
            model: "anthropic.claude-3-5-sonnet-20240620-v1:0".to_string(),
            messages: vec![json!({"role": "user", "content": "hello"})],
            system: Some("be brief".to_string()),
            max_tokens: 32,
            temperature: Some(0.1),
            top_p: Some(0.9),
            native_tools: Some(vec![json!({
                "type": "function",
                "function": {
                    "name": "lookup",
                    "description": "Lookup",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "query": {
                                "type": "string",
                                "pattern": "^harn",
                                "default": "harn"
                            }
                        }
                    }
                }
            })]),
            ..Default::default()
        }
    }
}
