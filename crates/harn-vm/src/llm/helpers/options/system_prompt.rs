use super::reminders::*;
use super::*;

#[derive(Clone, Copy)]
pub(super) enum SystemPromptPosition {
    Before,
    After,
}

pub(super) fn system_prompt_error(message: impl Into<String>) -> VmError {
    VmError::Thrown(VmValue::string(message.into()))
}

/// Parse a fragment's `position`. Canonical spellings only: `"before"`
/// (the default) places the fragment ahead of the primary system block,
/// `"after"` behind it. The legacy aliases (`prepend`/`prefix`/`start`,
/// `append`/`suffix`/`end`) are removed — a clear error names the two
/// accepted values.
pub(super) fn system_fragment_position(
    value: Option<&VmValue>,
    source: &str,
) -> Result<SystemPromptPosition, VmError> {
    let Some(value) = value else {
        return Ok(SystemPromptPosition::Before);
    };
    match value {
        VmValue::Nil => Ok(SystemPromptPosition::Before),
        VmValue::String(raw) => match raw.as_ref() {
            "before" => Ok(SystemPromptPosition::Before),
            "after" => Ok(SystemPromptPosition::After),
            other => Err(system_prompt_error(format!(
                "{source}.position: expected \"before\" or \"after\", got \"{other}\""
            ))),
        },
        other => Err(system_prompt_error(format!(
            "{source}.position: expected a string, got {}",
            other.type_name()
        ))),
    }
}

/// A fragment dict is enabled unless it carries `enabled: false` (or nil).
pub(super) fn enabled_system_prompt_part(part: &crate::value::DictMap) -> bool {
    !matches!(
        part.get("enabled"),
        Some(VmValue::Bool(false) | VmValue::Nil)
    )
}

/// The only keys a `system`-list fragment dict may carry. Anything else is a
/// hard error: removed aliases name their canonical replacement, unknown keys
/// name the whole fragment shape.
const SYSTEM_FRAGMENT_KEYS: &[&str] = &["content", "title", "position", "enabled"];

const SYSTEM_FRAGMENT_SHAPE: &str =
    "a system fragment is a string, or {content: string, title?: string, \
     position?: \"before\"|\"after\", enabled?: bool}";

const SYSTEM_REPLACEMENT_KEYS: &[&str] = &["mode", "content"];
const SYSTEM_REPLACEMENT_SHAPE: &str =
    "an exclusive system replacement is {mode: \"replace\", content: string}";

fn system_fragment_alias_fix(key: &str) -> Option<&'static str> {
    match key {
        "text" | "prompt" => Some("content"),
        "label" | "name" => Some("title"),
        _ => None,
    }
}

/// Reject any non-canonical key in a fragment dict, always naming the
/// canonical shape so the fix is unambiguous.
fn validate_system_fragment_keys(
    part: &crate::value::DictMap,
    source: &str,
) -> Result<(), VmError> {
    for (key, _) in part.iter() {
        let key: &str = key.as_ref();
        if SYSTEM_FRAGMENT_KEYS.contains(&key) {
            continue;
        }
        return Err(system_prompt_error(match system_fragment_alias_fix(key) {
            Some(canonical) => format!(
                "{source}: fragment key `{key}` was removed — use `{canonical}`. {SYSTEM_FRAGMENT_SHAPE}."
            ),
            None => format!("{source}: unknown fragment key `{key}` — {SYSTEM_FRAGMENT_SHAPE}."),
        }));
    }
    Ok(())
}

/// Parse the dict form of `system`, which is reserved for an exclusive
/// replacement root. Validation happens once at the assembly boundary that
/// owns prompt shape; downstream request normalization trusts the typed root.
fn replacement_system_prompt(
    options: Option<&crate::value::DictMap>,
) -> Result<Option<String>, VmError> {
    let Some(VmValue::Dict(spec)) = options.and_then(|options| options.get("system")) else {
        return Ok(None);
    };
    for (key, _) in spec.iter() {
        let key: &str = key.as_ref();
        if !SYSTEM_REPLACEMENT_KEYS.contains(&key) {
            return Err(system_prompt_error(format!(
                "system: unknown replacement key `{key}` — {SYSTEM_REPLACEMENT_SHAPE}."
            )));
        }
    }
    match spec.get("mode") {
        Some(VmValue::String(mode)) if mode.as_str() == "replace" => {}
        Some(VmValue::String(mode)) => {
            return Err(system_prompt_error(format!(
                "system.mode: expected \"replace\", got \"{mode}\""
            )));
        }
        Some(other) => {
            return Err(system_prompt_error(format!(
                "system.mode: expected a string, got {}",
                other.type_name()
            )));
        }
        None => {
            return Err(system_prompt_error(format!(
                "system: replacement dict must include `mode` — {SYSTEM_REPLACEMENT_SHAPE}."
            )));
        }
    }
    match spec.get("content") {
        Some(VmValue::String(content)) => Ok(Some(content.to_string())),
        Some(other) => Err(system_prompt_error(format!(
            "system.content: expected a string, got {}",
            other.type_name()
        ))),
        None => Err(system_prompt_error(format!(
            "system: replacement dict must include `content` — {SYSTEM_REPLACEMENT_SHAPE}."
        ))),
    }
}

/// The purpose recorded for a call that names none.
const UNATTRIBUTED_CALL_ROLE: &str = "unattributed";

fn context_call_role(options: Option<&crate::value::DictMap>) -> Result<String, VmError> {
    let parse = |key: &str| -> Result<Option<String>, VmError> {
        let Some(value) = options.and_then(|options| options.get(key)) else {
            return Ok(None);
        };
        match value {
            VmValue::Nil => Ok(None),
            VmValue::String(role) if !role.trim().is_empty() => Ok(Some(role.trim().to_string())),
            VmValue::String(_) => Err(system_prompt_error(format!(
                "{key}: expected a non-empty string"
            ))),
            other => Err(system_prompt_error(format!(
                "{key}: expected a string, got {}",
                other.type_name()
            ))),
        }
    };
    let declared_role = parse("call_role")?;
    let fixture_scope = parse("mock_scope")?;
    if let (Some(role), Some(scope)) = (&declared_role, &fixture_scope) {
        if role != scope {
            return Err(system_prompt_error(format!(
                "call_role `{role}` disagrees with mock_scope `{scope}`; \
                 both name the same semantic call purpose and must match"
            )));
        }
    }
    Ok(declared_role
        .or(fixture_scope)
        .unwrap_or_else(|| UNATTRIBUTED_CALL_ROLE.to_string()))
}

/// Whether a call with this purpose continues its session's conversation even
/// outside the agent loop: one that names no purpose, or the agent's own.
fn continues_conversation(role: &str) -> bool {
    matches!(
        role,
        UNATTRIBUTED_CALL_ROLE
            | "agent.main"
            | crate::llm::mock::DEFAULT_MOCK_SCOPE
            | crate::llm::mock::SHARED_MOCK_SCOPE
    )
}

/// Whether the agent loop marked this call as its own turn under `role`. An
/// agent may give its turns any purpose name, so the name alone cannot tell.
fn is_agent_turn(options: Option<&crate::value::DictMap>, role: &str) -> bool {
    matches!(
        options.and_then(|options| options.get("_agent_turn")),
        Some(VmValue::String(turn)) if turn.as_str() == role
    )
}

/// The agent session whose directive envelope this call continues: the
/// named `session_id`, else the ambient session. An auxiliary call such as a
/// completion judge, or one an application makes under its own name, keeps its
/// session for attribution but continues no conversation, so it receives
/// neither the envelope nor its authority declaration, and the directives stay
/// pending for the agent's next turn.
pub(crate) fn directive_session_id(
    options: Option<&crate::value::DictMap>,
) -> Result<Option<String>, VmError> {
    let role = context_call_role(options)?;
    if !continues_conversation(&role) && !is_agent_turn(options, &role) {
        return Ok(None);
    }
    Ok(options
        .and_then(|options| options.get("session_id"))
        .and_then(|value| match value {
            VmValue::String(value) if !value.is_empty() => Some(value.to_string()),
            _ => None,
        })
        .or_else(crate::agent_sessions::current_session_id))
}

/// Render one fragment dict into its block. An optional `title` becomes a
/// `## <title>` heading above the trimmed content.
pub(super) fn render_system_fragment(content: &str, part: &crate::value::DictMap) -> String {
    let title = part.get("title").map(VmValue::display).unwrap_or_default();
    let title = title.trim();
    let content = content.trim();
    if title.is_empty() {
        content.to_string()
    } else {
        format!("## {title}\n{content}")
    }
}

/// Expand the options-dict `system` key, when it is a LIST of fragments, into
/// [`crate::llm::prompt::PromptFragment`]s. Each item is either a bare string
/// (content, position `"before"`) or a dict with the canonical fragment shape
/// (`{content, title?, position?, enabled?}`). This is the single replacement
/// for the removed `system_preamble` / `system_prefix` / `system_context` /
/// `system_prompt_parts` keys (position `"before"`) and `system_appendix` /
/// `system_suffix` keys (position `"after"`). String-form `system` is the
/// primary block and is handled on the primary path, not here.
pub(super) fn append_system_list_fragments(
    out: &mut Vec<crate::llm::prompt::PromptFragment>,
    options: Option<&crate::value::DictMap>,
) -> Result<(), VmError> {
    let Some(VmValue::List(items)) = options.and_then(|options| options.get("system")) else {
        return Ok(());
    };
    for (index, item) in items.iter().enumerate() {
        append_system_fragment(out, item, index)?;
    }
    Ok(())
}

fn append_system_fragment(
    out: &mut Vec<crate::llm::prompt::PromptFragment>,
    item: &VmValue,
    index: usize,
) -> Result<(), VmError> {
    use crate::llm::prompt::PromptFragment;
    let source = format!("system[{index}]");
    match item {
        VmValue::String(text) => {
            out.push(PromptFragment::new(
                source.clone(),
                source,
                fragment_bucket(SystemPromptPosition::Before),
                text.to_string(),
            ));
            Ok(())
        }
        VmValue::Dict(part) => {
            validate_system_fragment_keys(part, &source)?;
            if !enabled_system_prompt_part(part) {
                return Ok(());
            }
            let content = part.get("content").map(VmValue::display).ok_or_else(|| {
                system_prompt_error(format!(
                    "{source}: fragment dict must include `content` — {SYSTEM_FRAGMENT_SHAPE}."
                ))
            })?;
            let position = system_fragment_position(part.get("position"), &source)?;
            out.push(PromptFragment::new(
                source.clone(),
                source,
                fragment_bucket(position),
                render_system_fragment(&content, part),
            ));
            Ok(())
        }
        other => Err(system_prompt_error(format!(
            "{source}: {SYSTEM_FRAGMENT_SHAPE}; got {}",
            other.type_name()
        ))),
    }
}

pub(super) fn fragment_bucket(
    position: SystemPromptPosition,
) -> crate::llm::prompt::FragmentBucket {
    match position {
        SystemPromptPosition::Before => crate::llm::prompt::FragmentBucket::Before,
        SystemPromptPosition::After => crate::llm::prompt::FragmentBucket::After,
    }
}

pub(super) fn system_prompt_fingerprint(system: &str) -> String {
    use sha2::Digest as _;

    let digest = sha2::Sha256::digest(system.as_bytes());
    format!("sha256:{}", hex::encode(digest))
}

#[cfg(test)]
thread_local! {
    static SYSTEM_PROMPT_METADATA_PROJECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn system_prompt_metadata_projections() -> usize {
    SYSTEM_PROMPT_METADATA_PROJECTIONS.with(std::cell::Cell::get)
}

pub fn system_prompt_metadata(system: &str) -> serde_json::Value {
    #[cfg(test)]
    SYSTEM_PROMPT_METADATA_PROJECTIONS.with(|count| count.set(count.get() + 1));
    let fingerprint = system_prompt_fingerprint(system);
    serde_json::json!({
        "content": system,
        "hash": fingerprint,
        "sha256": fingerprint,
        "bytes": system.len(),
    })
}

pub fn system_prompt_event_metadata(system: &str) -> serde_json::Value {
    let fingerprint = system_prompt_fingerprint(system);
    serde_json::json!({
        "hash": fingerprint,
        "sha256": fingerprint,
        "bytes": system.len(),
    })
}

pub fn compose_system_prompt(
    system: Option<String>,
    options: Option<&crate::value::DictMap>,
) -> Result<Option<String>, VmError> {
    compose_system_prompt_with_reminders(system, options, &[])
}

pub(super) fn compose_system_prompt_with_reminders(
    system: Option<String>,
    options: Option<&crate::value::DictMap>,
    rendered_reminders: &[RenderedReminder],
) -> Result<Option<String>, VmError> {
    Ok(assemble_system_prompt(system, options, rendered_reminders)?.system)
}

/// Build the system prompt as an ordered list of fragments and reduce them,
/// returning the assembled string together with per-fragment provenance.
///
/// This is the single assembly path: host-provided parts, the primary system
/// text, capability-gated tool guidance, and rendered system reminders all
/// flow through the same [`crate::llm::prompt::assemble`] reducer.
/// [`compose_system_prompt_with_reminders`] is the thin string-only wrapper.
pub fn assemble_system_prompt(
    system: Option<String>,
    options: Option<&crate::value::DictMap>,
    rendered_reminders: &[RenderedReminder],
) -> Result<crate::llm::prompt::AssembledPrompt, VmError> {
    use crate::llm::prompt::{assemble, FragmentBucket, PromptFragment};

    let call_role = context_call_role(options)?;
    let directive_authority = directive_session_id(options)?
        .filter(|session_id| crate::agent_sessions::exists(session_id))
        .map(|session_id| {
            let nonce = super::reminders::directive_nonce_for_session(&session_id);
            super::reminders::directive_nonce_instructions(&nonce)
        });
    if let Some(mut replacement) = replacement_system_prompt(options)? {
        if let Some(directive_authority) = directive_authority
            .as_deref()
            .filter(|authority| !replacement.contains(authority))
        {
            replacement.push_str("\n\n");
            replacement.push_str(directive_authority);
        }
        let mut assembled = crate::llm::prompt::replace(replacement);
        assembled.set_call_role(call_role);
        assembled.set_actor_chain(current_actor_chain_json());
        return Ok(assembled);
    }

    let mut fragments: Vec<PromptFragment> = Vec::new();
    // Host-provided surrounding fragments come from the LIST form of the
    // single `system` option key. Each fragment's `position` ("before" /
    // "after") lands it in the Before / After bucket around the primary block;
    // this is the one replacement for the removed `system_preamble` /
    // `system_prefix` / `system_context` / `system_prompt_parts` (before) and
    // `system_appendix` / `system_suffix` (after) keys.
    append_system_list_fragments(&mut fragments, options)?;

    // The agent loop hands us the primary block pre-decomposed into its
    // constituent parts (system text, MCP advisory, active skills, skill
    // catalog, progress nudge, loop/tool contracts) via `_system_fragments`,
    // so each part is individually auditable instead of opaque inside one
    // joined string. When present it fully supersedes the single-string
    // primary path (the `system` arg / `opts.system` is already represented as
    // one of those fragments).
    let decomposed = append_decomposed_primary_fragments(&mut fragments, options)?;
    if !decomposed {
        let primary_system = system
            .filter(|system| !system.trim().is_empty())
            .or_else(|| {
                // Only the STRING form of `system` is the primary block; the
                // LIST form is surrounding fragments (already appended above).
                options
                    .and_then(|options| options.get("system"))
                    .and_then(|value| match value {
                        VmValue::String(text) => Some(text.to_string()),
                        _ => None,
                    })
                    .filter(|system| !system.trim().is_empty())
            });
        if let Some(system) = primary_system {
            fragments.push(PromptFragment::new(
                "primary",
                "primary",
                FragmentBucket::Before,
                system,
            ));
        }
        append_context_profile_fragments(&mut fragments, options);
    }

    // Capability-gated tool guidance: each active tool that declares a
    // `guidance` string contributes an instruction fragment gated on the
    // tool's own presence. Tool and instruction share one source of truth and
    // cannot drift. Dormant until a tool actually carries `guidance`.
    append_tool_guidance_fragments(&mut fragments, options);

    if let Some(directive_authority) = directive_authority.filter(|authority| {
        !fragments
            .iter()
            .any(|fragment| fragment.body.contains(authority))
    }) {
        // Session reentry carries the saved primary prompt, including this
        // declaration, as one primary fragment. Insert it next to that same
        // primary text on the first turn so later tool guidance cannot move
        // across it and change the provider-visible prompt bytes.
        let index = fragments
            .iter()
            .position(|fragment| fragment.id == "primary" || fragment.id == "primary:system")
            .map_or(0, |index| index + 1);
        fragments.insert(
            index,
            PromptFragment::new(
                "directive-authority",
                "harn-runtime",
                FragmentBucket::Before,
                directive_authority,
            ),
        );
    }

    // Directives are intentionally NOT folded into the system fragments here.
    // The one context envelope is appended at the trailing user slot so the
    // assembled system string remains byte-identical as live directives change.
    let _ = rendered_reminders;

    let ctx = assemble_ctx(options);
    let mut assembled = assemble(&fragments, &ctx);
    assembled.set_call_role(call_role);
    assembled.set_actor_chain(current_actor_chain_json());
    Ok(assembled)
}

fn current_actor_chain_json() -> Option<serde_json::Value> {
    crate::agent_sessions::current_actor_chain().and_then(|chain| serde_json::to_value(chain).ok())
}

/// Names of the tools active for this call, read from the `tools` option
/// (either a list of tool dicts or a `{tools: [...]}` registry).
pub(super) fn tool_names_from_options(
    options: Option<&crate::value::DictMap>,
) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let Some(list) = options.and_then(|options| tool_entry_list(options.get("tools"))) else {
        return names;
    };
    for entry in list.iter() {
        if let Some(name) = entry
            .as_dict()
            .and_then(|dict| dict.get("name"))
            .map(VmValue::display)
            .filter(|name| !name.is_empty())
        {
            names.insert(name);
        }
    }
    names
}

/// Resolve the `tools` option into the flat list of tool dicts, accepting both
/// a bare list and a `{tools: [...]}` registry wrapper.
pub(super) fn tool_entry_list(value: Option<&VmValue>) -> Option<Vec<VmValue>> {
    match value? {
        VmValue::List(items) => Some((**items).clone()),
        VmValue::Dict(dict) => match dict.get("tools") {
            Some(VmValue::List(items)) => Some((**items).clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Append a capability-gated guidance fragment for every active tool that
/// declares a `guidance` string. The fragment is gated on the tool's own
/// presence so instruction and tool can never drift.
pub(super) fn append_tool_guidance_fragments(
    fragments: &mut Vec<crate::llm::prompt::PromptFragment>,
    options: Option<&crate::value::DictMap>,
) {
    use crate::llm::prompt::{FragmentBucket, PromptFragment};
    let Some(list) = options.and_then(|options| tool_entry_list(options.get("tools"))) else {
        return;
    };
    for entry in list.iter() {
        let Some(dict) = entry.as_dict() else {
            continue;
        };
        let Some(name) = dict
            .get("name")
            .map(VmValue::display)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let guidance = dict
            .get("guidance")
            .map(VmValue::display)
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty());
        let Some(guidance) = guidance else {
            continue;
        };
        fragments.push(
            PromptFragment::new(
                format!("tool:{name}.guidance"),
                format!("tool:{name}"),
                FragmentBucket::Before,
                guidance,
            )
            .requiring_tools(vec![name]),
        );
    }
}

/// Expand the agent loop's `_system_fragments` channel — an ordered list of
/// `{id, source?, body, bucket?, requires_tools?}` dicts — into primary-region
/// [`PromptFragment`]s. This is how `agent_build_turn_system` ships the
/// primary block already decomposed into its parts, so the whole system prompt
/// (not just the host parts and reminders) is auditable through `assemble`.
///
/// Returns `true` if the channel was present (a list), in which case the
/// caller skips the single-string primary path. An empty list still counts as
/// present: the agent computed zero non-empty parts, so there is no primary.
pub(super) fn append_decomposed_primary_fragments(
    fragments: &mut Vec<crate::llm::prompt::PromptFragment>,
    options: Option<&crate::value::DictMap>,
) -> Result<bool, VmError> {
    use crate::llm::prompt::{FragmentBucket, PromptFragment};
    let Some(VmValue::List(items)) = options.and_then(|options| options.get("_system_fragments"))
    else {
        return Ok(false);
    };
    for (index, item) in items.iter().enumerate() {
        let Some(dict) = item.as_dict() else {
            continue;
        };
        let Some(body) = dict.get("body").map(VmValue::display) else {
            continue;
        };
        let id = dict
            .get("id")
            .map(VmValue::display)
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("primary[{index}]"));
        let source = dict
            .get("source")
            .map(VmValue::display)
            .filter(|source| !source.is_empty())
            .unwrap_or_else(|| "primary".to_string());
        let requires_tools = match dict.get("requires_tools") {
            Some(VmValue::List(tools)) => tools.iter().map(VmValue::display).collect(),
            _ => Vec::new(),
        };
        let bucket = match dict
            .get("bucket")
            .map(VmValue::display)
            .map(|bucket| bucket.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("") | Some("before") => FragmentBucket::Before,
            Some("after") => FragmentBucket::After,
            Some(other) => {
                return Err(VmError::Runtime(format!(
                    "_system_fragments[{index}].bucket must be \"before\" or \"after\"; got {other:?}"
                )));
            }
        };
        let requires_caps = match dict.get("requires_caps") {
            Some(VmValue::List(caps)) => caps.iter().map(VmValue::display).collect(),
            _ => Vec::new(),
        };
        fragments.push(
            PromptFragment::new(id, source, bucket, body)
                .requiring_tools(requires_tools)
                .requiring_caps(requires_caps),
        );
    }
    Ok(true)
}

/// Expand a resolved project context profile into prompt fragments. Agent-loop
/// preflight usually forwards these through `_system_fragments`; this path is
/// for direct `llm_call` / `prompt_explain` users that pass `context_profile`.
pub(super) fn append_context_profile_fragments(
    fragments: &mut Vec<crate::llm::prompt::PromptFragment>,
    options: Option<&crate::value::DictMap>,
) {
    use crate::llm::prompt::{FragmentBucket, PromptFragment};
    let Some(profile) = options
        .and_then(|options| options.get("context_profile"))
        .and_then(VmValue::as_dict)
    else {
        return;
    };
    let Some(VmValue::List(items)) = profile.get("prompt_fragments") else {
        return;
    };
    for (index, item) in items.iter().enumerate() {
        let Some(dict) = item.as_dict() else {
            continue;
        };
        let Some(body) = dict
            .get("body")
            .or_else(|| dict.get("content"))
            .map(VmValue::display)
            .map(|body| body.trim().to_string())
            .filter(|body| !body.is_empty())
        else {
            continue;
        };
        let id = dict
            .get("id")
            .map(VmValue::display)
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("profile[{index}]"));
        let source = dict
            .get("source")
            .map(VmValue::display)
            .filter(|source| !source.is_empty())
            .unwrap_or_else(|| "profile".to_string());
        let requires_tools = match dict.get("requires_tools") {
            Some(VmValue::List(tools)) => tools.iter().map(VmValue::display).collect(),
            _ => Vec::new(),
        };
        let requires_caps = match dict.get("requires_caps") {
            Some(VmValue::List(caps)) => caps.iter().map(VmValue::display).collect(),
            _ => Vec::new(),
        };
        fragments.push(
            PromptFragment::new(id, source, FragmentBucket::Before, body)
                .requiring_tools(requires_tools)
                .requiring_caps(requires_caps),
        );
    }
}

pub(super) fn assemble_ctx(
    options: Option<&crate::value::DictMap>,
) -> crate::llm::prompt::AssembleCtx {
    crate::llm::prompt::AssembleCtx {
        tool_names: tool_names_from_options(options),
        caps: caps_from_options(options),
    }
}

pub(super) fn caps_from_options(
    options: Option<&crate::value::DictMap>,
) -> std::collections::BTreeSet<String> {
    let mut caps = std::collections::BTreeSet::new();
    let Some(options) = options else {
        return caps;
    };
    collect_caps(options.get("capabilities"), &mut caps);
    // NB: `profile.get("caps")` reads the context-profile's OWN internal
    // grant list (the profile shape, host-constructed) — not the removed
    // top-level `caps` option, which is now `capabilities`.
    if let Some(profile) = options.get("context_profile").and_then(VmValue::as_dict) {
        collect_caps(profile.get("caps"), &mut caps);
    }
    caps
}

pub(super) fn collect_caps(value: Option<&VmValue>, out: &mut std::collections::BTreeSet<String>) {
    match value {
        Some(VmValue::List(items)) => {
            for item in items.iter() {
                let cap = item.display();
                if !cap.is_empty() {
                    out.insert(cap);
                }
            }
        }
        Some(VmValue::Dict(dict)) => {
            for (key, value) in dict.iter() {
                if !matches!(value, VmValue::Bool(false) | VmValue::Nil) {
                    out.insert(key.to_string());
                }
            }
        }
        Some(value) => {
            let cap = value.display();
            if !cap.is_empty() {
                out.insert(cap);
            }
        }
        None => {}
    }
}
