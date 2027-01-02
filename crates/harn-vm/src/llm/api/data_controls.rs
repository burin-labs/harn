//! Projecting a caller's requested data posture onto the resolved provider's
//! declared controls, and the per-request receipt saying what happened.
//!
//! The receipt is the point. A host that asks for the strictest available
//! posture and gets back nothing must be able to tell "we asked and this
//! provider exposes no per-request control" from "we never asked" from "we
//! have not researched this provider" — three outcomes that all look like an
//! unchanged request body on the wire. Collapsing them to a boolean would let
//! absence read as success, which is the failure this feature exists to
//! prevent.
//!
//! One plan drives both application legs (body fields and headers) and the
//! receipt, so the receipt cannot describe a control the wire did not carry.

use serde::{Deserialize, Serialize};

use crate::llm_config::{
    DataControlDef, DataControlDialect, DataControlEffect, DataControlLocation, DataControlScope,
    DataControlsDef, DataPosture, TrainingDefault,
};

use super::dialect::StreamProtocol;

/// Whether this transport writes the plan's request controls on the wire.
#[derive(Clone, Copy)]
pub(crate) enum ControlDelivery {
    Written,
    Unsupported,
}

/// Exhaustive map from the live wire dialect to its registry name.
///
/// Written as a total match on purpose: adding a `StreamProtocol` variant
/// fails to compile here until someone decides what data controls mean on it.
pub(crate) fn dialect_of(protocol: StreamProtocol) -> DataControlDialect {
    match protocol {
        StreamProtocol::AnthropicSse => DataControlDialect::AnthropicSse,
        StreamProtocol::OpenAiSse => DataControlDialect::OpenAiSse,
        StreamProtocol::OllamaNdjson => DataControlDialect::OllamaNdjson,
        StreamProtocol::GeminiJson => DataControlDialect::GeminiJson,
        StreamProtocol::GeminiInteractionsSse => DataControlDialect::GeminiInteractionsSse,
    }
}

/// What Harn did about data controls on one request.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DataControlsOutcome {
    /// The caller left the posture at `default`. Harn set nothing and the
    /// provider's server-side default applies. This is not a claim about what
    /// that default is.
    NotRequested,
    /// At least one declared control was written onto this request, either
    /// explicitly requested or required by a governing inference boundary.
    Applied,
    /// The caller asked, the provider is researched, and it exposes no
    /// per-request control on this dialect. The posture was NOT achieved.
    NoControlAvailable,
    /// The caller asked and this provider carries no researched declaration.
    /// Nobody has checked; this is not the same claim as
    /// `no_control_available`.
    ProviderUnresearched,
}

impl DataControlsOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRequested => "not_requested",
            Self::Applied => "applied",
            Self::NoControlAvailable => "no_control_available",
            Self::ProviderUnresearched => "provider_unresearched",
        }
    }
}

/// One control as actually written onto this request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppliedDataControl {
    /// `"body"` or `"header"`.
    pub location: String,
    /// Dotted body path or header name.
    pub name: String,
    /// The value written, rendered as it went onto the wire.
    pub value: serde_json::Value,
    /// `"retention"` or `"training"`.
    pub effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caveat: Option<String>,
}

/// The per-request receipt. Attached to provider telemetry so a host, an eval
/// trial, and a transcript all read the same fact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DataControlsReceipt {
    /// The posture that actually applied to this request: the caller's own
    /// `data_controls` when they named one, otherwise the catalog's resolved
    /// `[data_controls_policy] default_posture`. It is the effective value,
    /// never a hard-coded `"default"`, so a reader can tell a deployment that
    /// ships the strict posture from one that never asked.
    pub requested_posture: String,
    pub outcome: DataControlsOutcome,
    pub provider: String,
    /// The route this receipt describes. A provider can sell one training
    /// posture on one model id and the opposite on another, so a receipt that
    /// named only the provider could not be read as a claim about this
    /// traffic.
    pub model: String,
    /// Whether this route trains on API traffic: the model row's own
    /// declaration when it carries one, otherwise the provider's. `None`
    /// means neither level has been researched, which is a weaker claim than
    /// `Some(TrainingDefault::Unspecified)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub training_default: Option<TrainingDefault>,
    /// This no-training fact relies on the host's credential-bound confirmation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_confirmation_applied: bool,
    /// The registry's `control_scope` for this provider, absent when the
    /// provider is unresearched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_scope: Option<DataControlScope>,
    /// Controls written onto this request. Empty for every outcome but
    /// `applied`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<AppliedDataControl>,
    /// The registry's one-line note for this route: the model row's own note
    /// when the row overrides its provider, otherwise the provider's. A
    /// discounted training route under a provider that otherwise does not
    /// train would read as safe if this reported the provider's line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Governing rule when an embedder supplied an inference boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_boundary_rule: Option<String>,
    /// Catalog locality and model-weight declarations used by that rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_catalog_evidence: Option<super::inference_boundary::InferenceCatalogEvidence>,
}

impl DataControlsReceipt {
    pub fn as_vm_dict(&self) -> crate::value::VmValue {
        let json = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        crate::schema::json_to_vm_value(&json)
    }
}

/// A resolved plan: the body and header writes owed to the request, plus the
/// receipt describing them.
///
/// Resolution and writing are separate steps on purpose. The body half is
/// written at the very end of request shaping, after the caller's
/// `provider_overrides` escape hatch, so a top-level override cannot silently
/// clobber a declared privacy control and leave the receipt claiming it was
/// applied. The registry wins; the receipt stays true.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataControlsPlan {
    pub body_writes: Vec<(String, serde_json::Value)>,
    pub headers: Vec<(String, String)>,
    pub receipt: DataControlsReceipt,
}

impl DataControlsPlan {
    /// Write the body half. Call this after every other body mutation.
    pub(crate) fn write_body(&self, body: &mut serde_json::Value) {
        for (path, value) in &self.body_writes {
            set_body_path(body, path, value.clone());
        }
    }
}

/// Why a route is refused under the strict posture, as a sentence a host can
/// show a person without rewording a privacy claim.
///
/// Applying "every declared per-request control" is not the same as achieving
/// the strict posture. On a route the provider trains on by default and
/// exposes no control for, there are zero controls to apply, so the request
/// would go out unchanged, the receipt would read `no_control_available`, and
/// the traffic would be trained on anyway. That is the absence-reads-as-
/// success failure this whole module exists to prevent, so the strict posture
/// refuses the call instead of quietly proceeding.
///
/// The refusal is deliberately narrow. It fires only when the effective
/// declaration says `trains` outright. `unspecified` and an unresearched
/// provider do not refuse, because "nobody has checked" must not silently
/// acquire the force of "we checked and it trains"; those keep reporting
/// themselves through the receipt.
pub(crate) fn training_refusal(
    provider: &str,
    model: &str,
    posture: DataPosture,
    receipt: &DataControlsReceipt,
) -> Option<String> {
    if posture != DataPosture::StrictestAvailable {
        return None;
    }
    if receipt.training_default != Some(crate::llm_config::TrainingDefault::Trains) {
        return None;
    }
    if receipt
        .applied
        .iter()
        .any(|control| control.effect == "training")
    {
        return None;
    }
    let sources = crate::llm_config::model_data_controls(model)
        .map(|controls| controls.sources)
        .or_else(|| {
            crate::llm_config::resolved_endpoint_data_controls(provider)
                .verified()
                .map(|controls| controls.sources)
        })
        .or_else(|| {
            crate::llm_config::provider_config(provider)
                .and_then(|definition| definition.data_controls)
                .map(|controls| controls.sources)
        })
        .unwrap_or_default();
    let citation = sources
        .first()
        .map(|url| format!(" See {url}."))
        .unwrap_or_default();
    Some(format!(
        "data_controls: refusing to call {model} on {provider}. The catalog records that this \
         route trains on API traffic, and it publishes no per-request control that would stop \
         it, so the strictest_available posture cannot be honored here. Choose a route that \
         does not train, or ask for the default posture to proceed knowing the traffic is \
         trained on.{citation}"
    ))
}

/// Resolve the caller's posture against the registry into the writes this
/// request owes and the receipt describing them.
///
/// Under the `Default` posture the plan is empty, so the request stays
/// byte-for-byte what the provider adapter built.
#[cfg(test)]
pub(crate) fn resolve(
    provider: &str,
    model: &str,
    dialect: DataControlDialect,
    posture: DataPosture,
) -> DataControlsPlan {
    resolve_for_boundary(
        provider,
        model,
        dialect,
        posture,
        None,
        None,
        ControlDelivery::Written,
    )
}

/// Apply only the training controls required by the host ceiling in addition
/// to the caller's requested posture. Default without a ceiling stays empty.
pub(crate) fn resolve_for_boundary(
    provider: &str,
    model: &str,
    dialect: DataControlDialect,
    posture: DataPosture,
    boundary: Option<super::inference_boundary::InferenceBoundary>,
    credential: Option<&str>,
    control_delivery: ControlDelivery,
) -> DataControlsPlan {
    let requested_posture = match posture {
        DataPosture::Default => "default",
        DataPosture::StrictestAvailable => "strictest_available",
    }
    .to_string();

    // The catalog's facts describe the local server, not one it passes on to.
    if boundary.is_some() && super::inference_boundary::local_facts_refuted(provider, model) {
        return DataControlsPlan {
            body_writes: Vec::new(),
            headers: Vec::new(),
            receipt: DataControlsReceipt {
                requested_posture,
                outcome: DataControlsOutcome::ProviderUnresearched,
                provider: provider.to_string(),
                model: model.to_string(),
                training_default: None,
                account_confirmation_applied: false,
                control_scope: None,
                applied: Vec::new(),
                note: None,
                inference_boundary_rule: None,
                inference_catalog_evidence: None,
            },
        };
    }

    let trusted = boundary.map(|_| crate::llm_config::trusted_data_controls(provider, model));
    let endpoint_scope = trusted
        .as_ref()
        .map(|facts| facts.endpoint.clone())
        .unwrap_or_else(|| crate::llm_config::resolved_endpoint_data_controls(provider));
    let declaration = if matches!(
        endpoint_scope,
        crate::llm_config::EndpointDataControls::Unverified
    ) {
        None
    } else {
        match &trusted {
            Some(facts) => facts.provider.clone().map(|mut declaration| {
                let selected = crate::llm_config::provider_config(provider)
                    .and_then(|definition| definition.data_controls);
                declaration.request_controls.retain(|control| {
                    selected
                        .as_ref()
                        .is_some_and(|definition| definition.request_controls.contains(control))
                });
                declaration
            }),
            None => crate::llm_config::provider_config(provider)
                .and_then(|definition| definition.data_controls),
        }
    };
    // The route's own declaration wins over its provider's, for both the
    // reported posture and the note a host may surface verbatim.
    let route_controls = match &trusted {
        Some(facts) => facts.model.clone(),
        None => crate::llm_config::model_data_controls(model),
    };
    let endpoint_controls = endpoint_scope.clone().verified();
    let selected_training = crate::llm_config::effective_training_default(provider, model);
    let account_confirmed = trusted.as_ref().is_some_and(|facts| {
        super::inference_boundary::account::confirmed(
            provider,
            credential,
            facts.no_training_requirements(),
        )
    });
    let training_default = match &trusted {
        Some(facts) => {
            let admitted = if account_confirmed {
                Some(TrainingDefault::DoesNotTrain)
            } else {
                intersect_training_facts(facts.training_default, selected_training)
            };
            crate::llm_config::execution_training_restrictions(provider, model)
                .into_iter()
                .fold(admitted, |current, restriction| {
                    intersect_training_facts(current, Some(restriction))
                })
        }
        None => selected_training,
    };
    let account_confirmation_applied =
        account_confirmed && training_default == Some(TrainingDefault::DoesNotTrain);
    let require_training_control = boundary.is_some_and(|boundary| {
        !boundary.allow_training_discounts
            && training_default != Some(TrainingDefault::DoesNotTrain)
    });
    let route_note = |provider_note: Option<String>| {
        if matches!(
            endpoint_scope,
            crate::llm_config::EndpointDataControls::Unverified
        ) {
            return None;
        }
        route_controls
            .as_ref()
            .map(|controls| controls.note.clone())
            .or_else(|| {
                endpoint_controls
                    .as_ref()
                    .map(|controls| controls.note.clone())
            })
            .unwrap_or(provider_note)
    };

    if posture == DataPosture::Default && !require_training_control {
        return DataControlsPlan {
            body_writes: Vec::new(),
            headers: Vec::new(),
            receipt: DataControlsReceipt {
                requested_posture,
                outcome: DataControlsOutcome::NotRequested,
                provider: provider.to_string(),
                model: model.to_string(),
                training_default,
                account_confirmation_applied,
                control_scope: declaration.as_ref().map(|entry| entry.control_scope),
                applied: Vec::new(),
                note: route_note(declaration.and_then(|entry| entry.note)),
                inference_boundary_rule: None,
                inference_catalog_evidence: None,
            },
        };
    }

    let Some(declaration) = declaration else {
        return DataControlsPlan {
            body_writes: Vec::new(),
            headers: Vec::new(),
            receipt: DataControlsReceipt {
                requested_posture,
                outcome: DataControlsOutcome::ProviderUnresearched,
                provider: provider.to_string(),
                model: model.to_string(),
                training_default,
                account_confirmation_applied,
                control_scope: None,
                applied: Vec::new(),
                note: route_note(None),
                inference_boundary_rule: None,
                inference_catalog_evidence: None,
            },
        };
    };

    let mut body_writes = Vec::new();
    let mut headers = Vec::new();
    let mut applied = Vec::new();
    for control in declaration
        .controls_for_dialect(dialect)
        .filter(|_| matches!(control_delivery, ControlDelivery::Written))
    {
        if posture == DataPosture::Default && control.effect != DataControlEffect::Training {
            continue;
        }
        match control.location {
            DataControlLocation::Body => {
                body_writes.push((control.name.clone(), control.value.as_json()));
                applied.push(applied_receipt(control, control.value.as_json()));
            }
            DataControlLocation::Header => {
                let rendered = control.value.as_header_value();
                headers.push((control.name.clone(), rendered.clone()));
                applied.push(applied_receipt(
                    control,
                    serde_json::Value::String(rendered),
                ));
            }
        }
    }

    let outcome = if applied.is_empty() {
        DataControlsOutcome::NoControlAvailable
    } else {
        DataControlsOutcome::Applied
    };

    DataControlsPlan {
        body_writes,
        headers,
        receipt: DataControlsReceipt {
            requested_posture,
            outcome,
            provider: provider.to_string(),
            model: model.to_string(),
            training_default,
            account_confirmation_applied,
            control_scope: Some(declaration.control_scope),
            applied,
            note: route_note(declaration.note),
            inference_boundary_rule: None,
            inference_catalog_evidence: None,
        },
    }
}

/// A package can restrict a route but cannot invent a no-training fact.
fn intersect_training_facts(
    trusted: Option<TrainingDefault>,
    selected: Option<TrainingDefault>,
) -> Option<TrainingDefault> {
    match (trusted, selected) {
        (None, _) | (_, None) => None,
        (Some(TrainingDefault::Unspecified), _) | (_, Some(TrainingDefault::Unspecified)) => {
            Some(TrainingDefault::Unspecified)
        }
        (Some(TrainingDefault::Trains), _) | (_, Some(TrainingDefault::Trains)) => {
            Some(TrainingDefault::Trains)
        }
        (Some(TrainingDefault::DoesNotTrain), Some(TrainingDefault::DoesNotTrain)) => {
            Some(TrainingDefault::DoesNotTrain)
        }
    }
}

fn applied_receipt(control: &DataControlDef, value: serde_json::Value) -> AppliedDataControl {
    AppliedDataControl {
        location: match control.location {
            DataControlLocation::Body => "body",
            DataControlLocation::Header => "header",
        }
        .to_string(),
        name: control.name.clone(),
        value,
        effect: match control.effect {
            DataControlEffect::Retention => "retention",
            DataControlEffect::Training => "training",
        }
        .to_string(),
        caveat: control.caveat.clone(),
    }
}

/// Write `value` at a dotted path, creating intermediate objects.
///
/// A non-object sitting where an intermediate object belongs is replaced: the
/// registry, not a caller's ad-hoc body, owns the shape of a declared control.
fn set_body_path(body: &mut serde_json::Value, path: &str, value: serde_json::Value) {
    let mut cursor = body;
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            if let Some(map) = cursor.as_object_mut() {
                map.insert(segment.to_string(), value);
            }
            return;
        }
        if !cursor.get(segment).is_some_and(|child| child.is_object()) {
            if let Some(map) = cursor.as_object_mut() {
                map.insert(segment.to_string(), serde_json::json!({}));
            } else {
                return;
            }
        }
        cursor = match cursor.get_mut(segment) {
            Some(child) => child,
            None => return,
        };
    }
}

/// Declared posture for a provider, for consumers that want the fact without
/// making a request.
pub fn declaration_for(provider: &str) -> Option<DataControlsDef> {
    crate::llm_config::provider_config(provider).and_then(|entry| entry.data_controls)
}

#[cfg(test)]
#[path = "data_controls_tests.rs"]
mod data_controls_tests;
