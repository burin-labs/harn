//! An embedder's ceiling on where one inference request may be sent.
//! The catalog supplies route facts; callers only choose their allowed reach.

use crate::llm_config::TrainingDefault;
use crate::value::{ErrorCategory, VmDictExt, VmError, VmValue};

use super::data_controls::DataControlsReceipt;
use super::errors::{LlmErrorKind, LlmErrorReason};

pub(super) mod account;
mod admission;
mod location;
pub use account::{
    capture_process_attestations, ProviderAccountAttestation, HOST_ACCOUNT_ATTESTATIONS_ENV,
};
pub use admission::{
    inference_admission_schemas, preflight_inference_admission, preview_inference_admission,
    DataControlsRefusal, InferenceAdmissionRequest, InferenceAdmissionSnapshot,
    InferenceAdmissionStatus, DATA_CONTROLS_TRAINING_REFUSED_RULE,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum DenialRule {
    LocalOnly,
    HostedOpenWeight,
    TrainingDefault,
    TrainingUnknown,
    EndpointUnrecognized,
    UnknownProvider,
    UntrustedLocalEndpoint,
    WireRouteChanged,
    ModelLocationUnknown,
}

impl DenialRule {
    fn as_str(self) -> &'static str {
        match self {
            Self::LocalOnly => "inference_boundary.local_only",
            Self::HostedOpenWeight => "inference_boundary.hosted_open_weight",
            Self::TrainingDefault => "inference_boundary.training_default",
            Self::TrainingUnknown => "inference_boundary.training_unknown",
            Self::EndpointUnrecognized => "inference_boundary.endpoint_unrecognized",
            Self::UnknownProvider => "inference_boundary.catalog_provider_unknown",
            Self::UntrustedLocalEndpoint => "inference_boundary.local_endpoint_untrusted",
            Self::WireRouteChanged => "inference_boundary.wire_route_changed",
            Self::ModelLocationUnknown => "inference_boundary.model_location_unknown",
        }
    }

    fn refuse(self, message: String) -> BoundaryDenial {
        BoundaryDenial {
            rule: self,
            message,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BoundaryDenial {
    rule: DenialRule,
    message: String,
}

impl BoundaryDenial {
    pub(crate) fn code(&self) -> &'static str {
        self.rule.as_str()
    }
}

impl std::fmt::Display for BoundaryDenial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.rule.as_str(), self.message)
    }
}

impl std::fmt::Debug for BoundaryDenial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl From<BoundaryDenial> for VmError {
    fn from(denial: BoundaryDenial) -> Self {
        let mut fields = std::collections::BTreeMap::new();
        fields.put_str("category", ErrorCategory::EgressBlocked.as_str());
        fields.put_str("kind", LlmErrorKind::Terminal.as_str());
        fields.put_str("reason", LlmErrorReason::PolicyDenied.as_str());
        fields.put_str("origin", "local");
        fields.put_str("rule", denial.rule.as_str());
        fields.put_str("code", denial.rule.as_str());
        fields.put_str("message", denial.to_string());
        fields.put_bool("retryable", false);
        VmError::Thrown(VmValue::dict(fields))
    }
}

use location::ModelLocation;
#[cfg(test)]
pub(super) use location::TEST_READ_TIMEOUT;
pub(crate) use location::{confirm as confirm_model_location, local_facts_refuted};

pub(crate) use harn_llm::inference::parse_host_boundary;
#[doc(inline)]
pub use harn_llm::inference::{
    InferenceBoundary, InferenceCatalogEvidence, InferenceReach, HOST_BOUNDARY_ENV,
};

fn host_boundary() -> Result<Option<InferenceBoundary>, String> {
    let raw = crate::stdlib::process::session_env_var(HOST_BOUNDARY_ENV)
        .map_err(|_| "inference_boundary.host_environment_unavailable".to_string())?;
    raw.as_deref().map(parse_host_boundary).transpose()
}

thread_local! {
    static AMBIENT_BOUNDARY: std::cell::RefCell<Option<InferenceBoundary>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn swap_ambient_boundary(next: Option<InferenceBoundary>) -> Option<InferenceBoundary> {
    AMBIENT_BOUNDARY.with(|slot| slot.replace(next))
}

pub(crate) fn current_ambient_boundary() -> Option<InferenceBoundary> {
    AMBIENT_BOUNDARY.with(|slot| *slot.borrow())
}

fn reach_rank(reach: InferenceReach) -> u8 {
    match reach {
        InferenceReach::LocalOnly => 0,
        InferenceReach::HostedOpenWeight => 1,
        InferenceReach::AnyHosted => 2,
    }
}

/// Nested scopes and explicit call options may tighten, never widen, the
/// destination ceiling installed by an outer host run.
pub(crate) fn meet(
    inherited: Option<InferenceBoundary>,
    requested: Option<InferenceBoundary>,
) -> Option<InferenceBoundary> {
    match (inherited, requested) {
        (Some(outer), Some(inner)) => Some(InferenceBoundary {
            reach: if reach_rank(outer.reach) <= reach_rank(inner.reach) {
                outer.reach
            } else {
                inner.reach
            },
            allow_training_discounts: outer.allow_training_discounts
                && inner.allow_training_discounts,
        }),
        (one, None) | (None, one) => one,
    }
}

pub(crate) fn effective(requested: Option<InferenceBoundary>) -> Option<InferenceBoundary> {
    effective_result(requested).unwrap_or(Some(InferenceBoundary {
        reach: InferenceReach::LocalOnly,
        allow_training_discounts: false,
    }))
}

pub(crate) fn effective_result(
    requested: Option<InferenceBoundary>,
) -> Result<Option<InferenceBoundary>, String> {
    let host = host_boundary()?;
    Ok(meet(meet(host, current_ambient_boundary()), requested))
}

pub(crate) fn parse_vm_value(value: &VmValue) -> Result<InferenceBoundary, VmError> {
    let VmValue::Dict(fields) = value else {
        return Err(VmError::Runtime(
            "inference_boundary: expected {reach, allow_training_discounts}".into(),
        ));
    };
    serde_json::from_value(crate::llm::helpers::vm_value_dict_to_json(fields))
        .map_err(|error| VmError::Runtime(format!("inference_boundary: {error}")))
}

#[derive(Clone, Copy)]
struct RouteFacts {
    local: bool,
    open_weight: Option<bool>,
    training_default: Option<TrainingDefault>,
    training_control_applied: bool,
}

/// Decide against the concrete route after routing and failover have resolved.
/// A missing catalog fact is a refusal, never a permissive default.
pub(crate) fn governing_rule(
    boundary: InferenceBoundary,
    provider: &str,
    model: &str,
    controls: &DataControlsReceipt,
) -> Result<&'static str, BoundaryDenial> {
    let evidence = catalog_evidence(provider, model, true)?;
    let location = location::confirmed(provider, model);
    let proven_here = location == Some(ModelLocation::ThisComputer);
    if !proven_here && (location.is_some() || evidence.local_runtime) {
        return not_proven_here(boundary, provider, model, location);
    }
    let facts = RouteFacts {
        local: evidence.local_runtime,
        open_weight: evidence.open_weight,
        training_default: controls.training_default,
        training_control_applied: controls
            .applied
            .iter()
            .any(|control| control.effect == "training"),
    };
    decide(boundary, provider, model, facts).map_err(|mut denial| {
        if let (DenialRule::TrainingUnknown | DenialRule::EndpointUnrecognized, Some(note)) =
            (denial.rule, &controls.note)
        {
            denial.message.push_str(". ");
            denial.message.push_str(note);
        }
        denial
    })
}

/// The rule for a route a gateway serves. Its local servers run on the
/// gateway's computer, so what this process knows about its own proves nothing.
pub(crate) fn served_rule(
    boundary: InferenceBoundary,
    provider: &str,
    model: &str,
    controls: &DataControlsReceipt,
) -> Result<&'static str, BoundaryDenial> {
    let rule = governing_rule(boundary, provider, model, controls)?;
    if crate::llm_config::trusted_local_runtime(provider) == Some(true) {
        return not_proven_here(boundary, provider, model, None);
    }
    Ok(rule)
}

/// A local server answers for this model, but nothing proves that the model
/// runs here. Only a boundary that already accepts training admits it, because
/// no confirmed statement about training covers the server behind it.
fn not_proven_here(
    boundary: InferenceBoundary,
    provider: &str,
    model: &str,
    location: Option<ModelLocation>,
) -> Result<&'static str, BoundaryDenial> {
    let (rule, reason, advice) = match (boundary.reach, boundary.allow_training_discounts) {
        (InferenceReach::AnyHosted, true) => return Ok("inference_boundary.any_hosted"),
        (InferenceReach::AnyHosted, false) => (
            DenialRule::TrainingUnknown,
            "Harn can't confirm that your text isn't used for training there",
            ", or allow training-based discounts (`allow_training_discounts`) in the privacy settings",
        ),
        (InferenceReach::HostedOpenWeight, _) => (
            DenialRule::HostedOpenWeight,
            "Harn can't confirm that it is open-weight there",
            "",
        ),
        (InferenceReach::LocalOnly, _) => (
            DenialRule::LocalOnly,
            "the privacy settings allow only models on this computer",
            "",
        ),
    };
    Err(if location == Some(ModelLocation::RemoteHost) {
        rule.refuse(format!(
            "Nothing was sent. Ollama runs {model} on another server, and {reason}. Choose a model installed on this computer{advice}."
        ))
    } else {
        DenialRule::ModelLocationUnknown.refuse(format!(
            "Nothing was sent. Harn can't confirm that {provider}/{model} runs on this computer: {}.",
            ModelLocation::explain(location)
        ))
    })
}

pub(crate) fn catalog_evidence(
    provider: &str,
    model: &str,
    enforce_host_ceiling: bool,
) -> Result<InferenceCatalogEvidence, BoundaryDenial> {
    let provider_def = crate::llm_config::provider_config(provider)
        .ok_or_else(|| DenialRule::UnknownProvider.refuse(provider.to_string()))?;
    let local_runtime = if enforce_host_ceiling {
        crate::llm_config::trusted_local_runtime(provider)
            .ok_or_else(|| DenialRule::UnknownProvider.refuse(provider.to_string()))?
    } else {
        provider_def.local_runtime.is_some()
    };
    if local_runtime && !is_loopback_endpoint(&crate::llm_config::resolve_base_url(&provider_def)) {
        return Err(DenialRule::UntrustedLocalEndpoint.refuse(format!(
            "{provider}/{model} does not resolve to a loopback endpoint"
        )));
    }
    // The provider's server is here. The model behind it may not be.
    let refuted = local_runtime && local_facts_refuted(provider, model);
    Ok(InferenceCatalogEvidence {
        local_runtime: local_runtime && !refuted,
        open_weight: if refuted {
            None
        } else {
            let (owner, identity) = crate::llm::managed_supply::logical_route(provider, model)
                .map_err(|_| DenialRule::UnknownProvider.refuse(provider.to_string()))?;
            if enforce_host_ceiling {
                crate::llm_config::trusted_open_weight(&owner, &identity)
            } else {
                crate::llm_config::model_catalog_entry_for_route(&owner, &identity)
                    .and_then(|row| row.open_weight)
            }
        },
    })
}

/// Whether `provider` is a local model server that answers on this computer.
/// A local provider pointed at another host is not.
pub(crate) fn runs_on_this_computer(provider: &str) -> bool {
    crate::llm_config::provider_config(provider).is_some_and(|provider_def| {
        provider_def.local_runtime.is_some()
            && is_loopback_endpoint(&crate::llm_config::resolve_base_url(&provider_def))
    })
}

fn is_loopback_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn decide(
    boundary: InferenceBoundary,
    provider: &str,
    model: &str,
    facts: RouteFacts,
) -> Result<&'static str, BoundaryDenial> {
    let rule = if facts.local {
        "inference_boundary.local_runtime"
    } else {
        match boundary.reach {
            InferenceReach::LocalOnly => {
                return Err(DenialRule::LocalOnly
                    .refuse(format!("hosted route {provider}/{model} refused")));
            }
            InferenceReach::HostedOpenWeight => {
                if facts.open_weight != Some(true) {
                    return Err(DenialRule::HostedOpenWeight.refuse(format!(
                        "{provider}/{model} is not cataloged as open-weight"
                    )));
                }
                "inference_boundary.hosted_open_weight"
            }
            InferenceReach::AnyHosted => "inference_boundary.any_hosted",
        }
    };

    if facts.local || facts.training_control_applied {
        return Ok(rule);
    }
    match facts.training_default {
        Some(TrainingDefault::DoesNotTrain) => Ok(rule),
        Some(TrainingDefault::Trains) if boundary.allow_training_discounts => Ok(rule),
        Some(TrainingDefault::Trains) => Err(DenialRule::TrainingDefault.refuse(format!(
            "{provider}/{model} trains on API traffic without an applied training control"
        ))),
        // No training fact holds for an address Harn does not know, so the
        // address is the reason the caller can act on.
        _ if !crate::llm_config::endpoint_recognized(provider) => {
            Err(DenialRule::EndpointUnrecognized.refuse(format!(
                "the configured endpoint for {provider} is not one Harn knows, so Harn cannot confirm a no-training fact for {provider}/{model}"
            )))
        }
        _ => Err(DenialRule::TrainingUnknown.refuse(format!(
            "Harn cannot confirm a no-training fact for {provider}/{model}"
        ))),
    }
}

/// Conservative guard shared by every live chat transport, including native
/// adapters that do not yet project per-request data controls. The shared
/// HTTP transport checks again against the control plan it actually writes.
pub(crate) fn preflight(
    boundary: Option<InferenceBoundary>,
    provider: &str,
    model: &str,
    controls: &DataControlsReceipt,
) -> Result<Option<&'static str>, VmError> {
    // An explicitly supplied but malformed host ceiling is a refusal even
    // when the resolved model is local; no fallback may mask bad authority.
    let Some(boundary) = effective_result(boundary).map_err(VmError::Runtime)? else {
        return Ok(None);
    };
    governing_rule(boundary, provider, model, controls)
        .map(Some)
        .map_err(VmError::from)
}

pub(crate) async fn preflight_chat(
    request: &super::options::LlmRequestPayload,
) -> Result<Option<&'static str>, VmError> {
    let boundary = effective_result(request.inference_boundary).map_err(VmError::Runtime)?;
    if boundary.is_some() {
        confirm_model_location(&request.provider, &request.model).await?;
    }
    let controls = chat_controls(
        &request.provider,
        &request.model,
        request.data_controls,
        boundary,
        request.api_mode,
        Some(&request.api_key),
    );
    preflight(
        request.inference_boundary,
        &request.provider,
        &request.model,
        &controls.receipt,
    )
}

/// The concrete route admitted before a provider adapter shapes its request.
/// It travels to the last wire boundary instead of reconstructing admission
/// from mutable project options or the provider's response.
pub(crate) struct ApprovedWireRoute {
    provider: String,
    endpoint: String,
    model: String,
}

impl ApprovedWireRoute {
    pub(crate) fn capture(
        boundary: Option<InferenceBoundary>,
        provider: &str,
        endpoint: &str,
        model: &str,
    ) -> Option<Self> {
        boundary.map(|_| Self {
            provider: provider.to_string(),
            endpoint: endpoint.to_string(),
            model: model.to_string(),
        })
    }

    pub(crate) fn verify(
        &self,
        provider: &str,
        endpoint: &str,
        body: &serde_json::Value,
    ) -> Result<(), VmError> {
        self.verify_model(
            provider,
            endpoint,
            body.get("model").and_then(serde_json::Value::as_str),
            body,
        )
    }

    /// URL-routed providers carry the model in the endpoint instead of the body.
    pub(crate) fn verify_url_model(
        &self,
        provider: &str,
        endpoint: &str,
        model: &str,
        body: &serde_json::Value,
    ) -> Result<(), VmError> {
        if body
            .get("model")
            .is_some_and(|value| value.as_str() != Some(model))
        {
            return Err(DenialRule::WireRouteChanged
                .refuse("the final wire route differs from the admitted route".into())
                .into());
        }
        self.verify_model(provider, endpoint, Some(model), body)
    }

    fn verify_model(
        &self,
        provider: &str,
        endpoint: &str,
        model: Option<&str>,
        body: &serde_json::Value,
    ) -> Result<(), VmError> {
        let fallback_models = provider == "openrouter"
            && ["models", "fallbacks"].iter().any(|key| {
                body.get(key).is_some_and(|value| {
                    !value.is_null() && value.as_array().is_none_or(|models| !models.is_empty())
                })
            });
        if self.provider != provider
            || self.endpoint != endpoint
            || model != Some(self.model.as_str())
            || fallback_models
        {
            return Err(DenialRule::WireRouteChanged
                .refuse("the final wire route differs from the admitted route".into())
                .into());
        }
        Ok(())
    }
}

fn chat_controls(
    provider: &str,
    model: &str,
    requested_posture: crate::llm_config::DataPosture,
    boundary: Option<InferenceBoundary>,
    api_mode: super::options::LlmApiMode,
    credential: Option<&str>,
) -> super::data_controls::DataControlsPlan {
    // The shared HTTP transports apply the resolved data-control plan again
    // at send time. Native/ACP/Responses adapters do not, so never credit a
    // planned no-training control to one of those routes.
    let shared_transport = !matches!(provider, "bedrock" | "azure_openai" | "vertex" | "gemini")
        && !crate::llm::providers::AcpProvider::is_configured_acp(provider)
        && !crate::llm::capabilities::should_use_responses_transport(
            provider,
            model,
            api_mode == super::options::LlmApiMode::Responses,
        );
    let posture = if shared_transport {
        requested_posture
    } else {
        crate::llm_config::DataPosture::Default
    };
    super::data_controls::resolve_for_boundary(
        provider,
        model,
        super::data_controls::dialect_of(
            super::DialectContract::for_route(provider, model).stream_protocol(),
        ),
        posture,
        boundary,
        credential,
        if shared_transport {
            super::data_controls::ControlDelivery::Written
        } else {
            super::data_controls::ControlDelivery::Unsupported
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_wire_route_refuses_changes_after_admission() {
        let approved = ApprovedWireRoute::capture(
            Some(InferenceBoundary {
                reach: InferenceReach::AnyHosted,
                allow_training_discounts: false,
            }),
            "openrouter",
            "https://approved.example/v1/chat/completions",
            "known-model",
        )
        .unwrap();
        let body = serde_json::json!({"model": "known-model"});
        assert!(approved
            .verify(
                "openrouter",
                "https://approved.example/v1/chat/completions",
                &body
            )
            .is_ok());
        assert!(approved
            .verify(
                "other-provider",
                "https://approved.example/v1/chat/completions",
                &body
            )
            .is_err());
        assert!(approved
            .verify(
                "openrouter",
                "https://redirected.example/v1/chat/completions",
                &body
            )
            .is_err());
        assert!(approved
            .verify(
                "openrouter",
                "https://approved.example/v1/chat/completions",
                &serde_json::json!({"model":"other-model"})
            )
            .is_err());
        assert!(approved
            .verify(
                "openrouter",
                "https://approved.example/v1/chat/completions",
                &serde_json::json!({"model":"known-model", "models":["other-model"]})
            )
            .is_err());
    }

    #[test]
    fn local_provider_tag_does_not_make_a_remote_endpoint_local() {
        assert!(is_loopback_endpoint("http://127.0.0.2:11434"));
        assert!(is_loopback_endpoint("http://[::1]:11434"));
        assert!(!is_loopback_endpoint("https://localhost.example.com:11434"));
        assert!(!is_loopback_endpoint("https://api.example.com:11434"));
    }

    #[test]
    fn malformed_host_ceiling_fails_closed() {
        assert!(
            parse_host_boundary(r#"{"reach":"unexpected","allow_training_discounts":true}"#)
                .unwrap_err()
                .contains("host_boundary_malformed")
        );
    }

    #[test]
    fn host_ceiling_reads_a_literal_session_grant() {
        use crate::security::{
            EnvironmentPolicyKind, GrantSourceSpec, GrantSpec, SessionEnvironment,
        };

        let environment = SessionEnvironment::launch(
            EnvironmentPolicyKind::Granted,
            vec![GrantSpec {
                name: HOST_BOUNDARY_ENV.into(),
                source: GrantSourceSpec::Literal {
                    value: r#"{"reach":"local_only","allow_training_discounts":false}"#.into(),
                },
                expose_as_env: Some(HOST_BOUNDARY_ENV.into()),
                for_command: None,
                expose_to: crate::security::GrantAudience::InProcess,
            }],
            &|_| None,
        )
        .unwrap();
        let _guard = crate::stdlib::process::declare_session_environment_if_absent(environment);
        assert_eq!(
            effective(None),
            Some(InferenceBoundary {
                reach: InferenceReach::LocalOnly,
                allow_training_discounts: false,
            })
        );
    }

    #[test]
    fn local_ceiling_refuses_a_hosted_route_before_training_facts() {
        let result = decide(
            InferenceBoundary {
                reach: InferenceReach::LocalOnly,
                allow_training_discounts: false,
            },
            "hosted",
            "model",
            RouteFacts {
                local: false,
                open_weight: Some(true),
                training_default: Some(TrainingDefault::DoesNotTrain),
                training_control_applied: false,
            },
        );
        assert!(result.unwrap_err().to_string().contains("local_only"));
    }

    #[test]
    fn unknown_training_never_reads_as_no_training() {
        let result = decide(
            InferenceBoundary {
                reach: InferenceReach::AnyHosted,
                allow_training_discounts: false,
            },
            "hosted",
            "model",
            RouteFacts {
                local: false,
                open_weight: None,
                training_default: None,
                training_control_applied: false,
            },
        );
        assert!(result.unwrap_err().to_string().contains("training_unknown"));
    }

    #[test]
    fn open_weight_tier_needs_positive_catalog_evidence() {
        let boundary = InferenceBoundary {
            reach: InferenceReach::HostedOpenWeight,
            allow_training_discounts: false,
        };
        let facts = RouteFacts {
            local: false,
            open_weight: None,
            training_default: Some(TrainingDefault::DoesNotTrain),
            training_control_applied: false,
        };
        assert!(decide(boundary, "hosted", "model", facts)
            .unwrap_err()
            .to_string()
            .contains("hosted_open_weight"));
        assert_eq!(
            decide(
                boundary,
                "hosted",
                "model",
                RouteFacts {
                    open_weight: Some(true),
                    ..facts
                }
            )
            .unwrap(),
            "inference_boundary.hosted_open_weight"
        );
    }

    #[test]
    fn training_route_needs_applied_control_or_explicit_discount() {
        let boundary = InferenceBoundary {
            reach: InferenceReach::AnyHosted,
            allow_training_discounts: false,
        };
        let facts = RouteFacts {
            local: false,
            open_weight: Some(true),
            training_default: Some(TrainingDefault::Trains),
            training_control_applied: false,
        };
        assert!(decide(boundary, "hosted", "model", facts)
            .unwrap_err()
            .to_string()
            .contains("training_default"));
        assert_eq!(
            decide(
                InferenceBoundary {
                    allow_training_discounts: true,
                    ..boundary
                },
                "hosted",
                "model",
                facts,
            )
            .unwrap(),
            "inference_boundary.any_hosted"
        );
    }

    #[tokio::test]
    async fn scope_follows_a_spawned_worker_and_refuses_widening() {
        let outer = InferenceBoundary {
            reach: InferenceReach::LocalOnly,
            allow_training_discounts: false,
        };
        let wider = InferenceBoundary {
            reach: InferenceReach::AnyHosted,
            allow_training_discounts: true,
        };
        crate::orchestration::scope_inference_boundary(outer, async move {
            assert_eq!(effective(Some(wider)), Some(outer));
            let child = tokio::spawn(crate::orchestration::scope_inline_subtask(async move {
                effective(Some(wider))
            }));
            assert_eq!(child.await.expect("worker joins"), Some(outer));
        })
        .await;
        assert_eq!(current_ambient_boundary(), None);
    }
}
