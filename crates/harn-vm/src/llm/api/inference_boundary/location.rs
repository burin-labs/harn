//! Where a model behind a server on this computer really runs.
//!
//! A loopback address proves only where the server is. Ollama also serves
//! models that run on its own hosts, through the same address. Its model list
//! is the evidence: a model runs here only when the list holds exactly that
//! model and names no remote host for it, and Ollama doesn't pass it on by name.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::is_loopback_endpoint;
use crate::llm::api::ollama::{parse_ollama_models, passed_on_by_name};
use crate::value::VmError;

const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
thread_local! {
    /// Lets a test meet a server that never answers without the real wait.
    pub(in crate::llm::api) static TEST_READ_TIMEOUT: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

fn read_timeout() -> Duration {
    #[cfg(test)]
    if let Some(timeout) = TEST_READ_TIMEOUT.get() {
        return timeout;
    }
    READ_TIMEOUT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModelLocation {
    ThisComputer,
    /// The server passes requests for this model on to another host.
    RemoteHost,
    NotListed,
    ListUnreadable,
}

static LOCATIONS: OnceLock<Mutex<HashMap<(String, String), ModelLocation>>> = OnceLock::new();

fn key(provider: &str, model: &str) -> Option<(String, String)> {
    let definition = crate::llm_config::provider_config(provider)?;
    let base_url = crate::llm_config::resolve_base_url(&definition);
    (crate::llm_config::trusted_local_runtime(provider)? && is_loopback_endpoint(&base_url))
        .then(|| (base_url, crate::llm_config::wire_model_id(model)))
}

/// Ask the server again before every model request. The answer is not reused
/// for a later one: the same name can be replaced by a remote model meanwhile.
/// A server that can't be reached is the ordinary connection error.
pub(crate) async fn confirm(provider: &str, model: &str) -> Result<(), VmError> {
    let Some(key) = key(provider, model) else {
        return Ok(());
    };
    crate::llm::ensure_real_llm_allowed(provider)?;
    let location = read(provider, &key.0, &key.1)
        .await
        .map_err(|error| crate::llm::api::reqwest_send_error(provider, "request", error))?;
    LOCATIONS
        .get_or_init(Default::default)
        .lock()
        .expect("model location lock poisoned")
        .insert(key, location);
    Ok(())
}

/// The last confirmed location. `None` means nobody asked the server yet, or
/// the provider isn't a local one.
pub(super) fn confirmed(provider: &str, model: &str) -> Option<ModelLocation> {
    let key = key(provider, model)?;
    LOCATIONS
        .get()?
        .lock()
        .expect("model location lock poisoned")
        .get(&key)
        .copied()
}

/// The server was asked and didn't prove that the model runs here, so nothing
/// the catalog says about the local provider holds for this model.
pub(crate) fn local_facts_refuted(provider: &str, model: &str) -> bool {
    confirmed(provider, model).is_some_and(|location| location != ModelLocation::ThisComputer)
}

async fn read(
    provider: &str,
    base_url: &str,
    model: &str,
) -> Result<ModelLocation, reqwest::Error> {
    // Any provider can point at an Ollama server. Only one that clearly isn't
    // Ollama keeps the provider's own locality.
    if provider != "ollama" {
        match answers_as_ollama(base_url).await? {
            Some(true) => {}
            Some(false) => return Ok(ModelLocation::ThisComputer),
            None => return Ok(ModelLocation::ListUnreadable),
        }
    }
    let listed = get(base_url, "/api/tags")
        .await?
        .filter(|(status, _)| status.is_success())
        .and_then(|(_, body)| parse_ollama_models(&body));
    if passed_on_by_name(model) {
        return Ok(ModelLocation::RemoteHost);
    }
    Ok(match listed {
        None => ModelLocation::ListUnreadable,
        Some(models) => match models.iter().find(|listed| listed.is(model)) {
            None => ModelLocation::NotListed,
            Some(listed) if listed.runs_here => ModelLocation::ThisComputer,
            Some(_) => ModelLocation::RemoteHost,
        },
    })
}

/// `None` means the answer doesn't settle it: a busy or failing Ollama must not
/// pass for another server.
async fn answers_as_ollama(base_url: &str) -> Result<Option<bool>, reqwest::Error> {
    Ok(match get(base_url, "/api/version").await? {
        Some((status, body)) if status.is_success() => Some(
            body.get("version")
                .is_some_and(serde_json::Value::is_string),
        ),
        Some((status, _)) if status.is_client_error() => Some(false),
        _ => None,
    })
}

/// Read from the exact host the model request goes to. `localhost` is not
/// rewritten, because its two addresses can belong to different servers.
/// `Err` means nothing accepted the connection, `None` that no complete answer
/// came. A body that isn't JSON is `Null`.
async fn get(
    base_url: &str,
    path: &str,
) -> Result<Option<(reqwest::StatusCode, serde_json::Value)>, reqwest::Error> {
    let Ok(mut url) = url::Url::parse(base_url) else {
        return Ok(None);
    };
    let root = url.path().trim_end_matches('/');
    let root = root.strip_suffix("/v1").unwrap_or(root).to_string();
    url.set_path(&format!("{root}{path}"));
    url.set_query(None);
    let response = match crate::llm::utility_client_for_base_url(base_url)
        .get(url)
        .timeout(read_timeout())
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_connect() => return Err(error),
        Err(_) => return Ok(None),
    };
    let status = response.status();
    Ok(response
        .bytes()
        .await
        .ok()
        .map(|body| (status, serde_json::from_slice(&body).unwrap_or_default())))
}

impl ModelLocation {
    /// Why this model doesn't count as local, and what a person can do.
    pub(super) fn explain(location: Option<Self>) -> &'static str {
        match location {
            Some(Self::ThisComputer) => "the model runs on this computer",
            Some(Self::RemoteHost) => {
                "Ollama runs it on another server"
            }
            Some(Self::NotListed) => {
                "Ollama doesn't list it as installed. Check the name with `ollama list`, or install the model"
            }
            Some(Self::ListUnreadable) => {
                "its server gave no usable answer about its installed models. Restart the server, then try again"
            }
            None => "the server wasn't asked",
        }
    }
}
