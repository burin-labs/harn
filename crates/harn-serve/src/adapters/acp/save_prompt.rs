//! Saving a prompt ahead of its turn: on arrival of `session/prompt`, or alone
//! through `session/save_prompt`.

use super::*;

impl AcpServer {
    /// Save a prompt under its `messageId` and start nothing. The
    /// `session/prompt` that later carries the same id continues it.
    pub(super) async fn handle_session_save_prompt(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        let Some(session_id) = session_id_param(params) else {
            self.send_error(id, -32602, "Missing sessionId");
            return;
        };
        let to_save = schema::normalize_acp_prompt(params)
            .and_then(|prompt| prompt_to_save(&prompt, "session/save_prompt"));
        let (message_id, content) = match to_save {
            Ok(Some(to_save)) => to_save,
            Ok(None) => {
                self.send_error(id, -32602, "session/save_prompt: the prompt is empty");
                return;
            }
            Err(message) => {
                self.send_error(id, -32602, &message);
                return;
            }
        };
        if !self.sessions.contains_key(&session_id) {
            self.send_error(id, -32602, &format!("Unknown session: {session_id}"));
            return;
        }
        if let Err(error) = harn_vm::agent_sessions::open_or_create_with_actor_chain(
            Some(session_id.clone()),
            self.actor_chain(),
        ) {
            self.send_session_open_error(id, &error);
            return;
        }
        let _session_guard = harn_vm::agent_sessions::enter_current_session(session_id.clone());
        if let Err(message) = self.sync_session_root_from_workspace_anchor(&session_id) {
            self.send_error(id, -32000, &message);
            return;
        }
        let store_scope = self.sessions[&session_id].store_scope.clone();
        let saved = store_scope
            .run(harn_vm::save_prompt(&session_id, &message_id, &content))
            .await;
        let mut result = serde_json::json!({"sessionId": session_id, "messageId": message_id});
        match saved {
            Ok(harn_vm::PromptSave::Saved | harn_vm::PromptSave::AlreadySaved) => {
                result["saved"] = true.into();
                result["messageIndex"] =
                    harn_vm::agent_sessions::saved_prompt_index(&session_id).into();
            }
            Ok(harn_vm::PromptSave::Left(reason)) => {
                result["saved"] = false.into();
                result["reason"] = reason.into();
            }
            Err(error) => {
                self.send_error(id, -32000, &error.to_string());
                return;
            }
        }
        self.send_response(id, result);
    }
}

/// What `session/prompt` saves before the turn, when it asks for that.
pub(super) fn save_on_arrival(
    params: &serde_json::Value,
    prompt: &schema::NormalizedAcpPrompt,
) -> Result<Option<(String, serde_json::Value)>, String> {
    match params.get("saveOnArrival") {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => Ok(None),
        Some(serde_json::Value::Bool(true)) => {
            prompt_to_save(prompt, "session/prompt: saveOnArrival")
        }
        Some(_) => Err("session/prompt: saveOnArrival must be a boolean".to_string()),
    }
}

/// The saved message a `session/prompt` with an empty `prompt` asks to continue.
pub(super) fn continued_message_id(params: &serde_json::Value) -> Option<String> {
    let empty = params["prompt"].as_array().is_some_and(Vec::is_empty);
    let message_id = params["messageId"].as_str().map(str::trim);
    message_id
        .filter(|id| empty && !id.is_empty())
        .map(str::to_string)
}

/// Give a continued prompt the content it was saved with.
pub(super) fn take_content(prompt: &mut schema::NormalizedAcpPrompt, content: serde_json::Value) {
    prompt.content = match content {
        serde_json::Value::Array(blocks) => blocks,
        text => vec![serde_json::json!({"type": "text", "text": text})],
    };
    prompt.text = schema::prompt_text_from_content(&prompt.content);
    prompt.messages = schema::prompt_messages_for_content(&prompt.content, &prompt.correlation);
}

/// The message id and content to save, or `None` for an empty prompt. Plain text
/// is saved as text, the way an agent loop adds it.
fn prompt_to_save(
    prompt: &schema::NormalizedAcpPrompt,
    asked_by: &str,
) -> Result<Option<(String, serde_json::Value)>, String> {
    let Some(message_id) = prompt.correlation.message_id.clone() else {
        return Err(format!("{asked_by} requires a messageId"));
    };
    let only_text = prompt.content.iter().all(|block| block["type"] == "text");
    let content = if only_text {
        if prompt.text.trim().is_empty() {
            return Ok(None);
        }
        serde_json::Value::String(prompt.text.clone())
    } else {
        serde_json::Value::Array(prompt.content.clone())
    };
    Ok(Some((message_id, content)))
}
