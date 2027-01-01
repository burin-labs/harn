use super::*;

impl AcpServer {
    pub(super) fn session_restore_result(
        &self,
        session_id: &str,
    ) -> Result<serde_json::Value, String> {
        let session = self
            .sessions
            .get(session_id)
            .ok_or_else(|| format!("unknown session: {session_id}"))?;
        let session_value = self.session_item_json(session_id, "live", None)?;
        let mut result = serde_json::json!({
            "sessionId": session_id,
            "session": session_value,
            "workspaceCheckpointTracking": session.workspace_checkpoint,
            "modes": modes::session_mode_state(&session.current_mode_id),
            "configOptions": self.config_options_for_session(session_id, &session.current_mode_id),
        });
        // A prompt whose turn is running has no reply yet, but one is coming.
        if session.host_bridge.is_none() {
            if let Some(message_id) = harn_vm::agent_sessions::unanswered_prompt(session_id) {
                result["unansweredMessageId"] = message_id.into();
            }
        }
        Ok(result)
    }

    pub(super) fn session_item_json(
        &self,
        session_id: &str,
        live_state: &str,
        last_event_id: Option<u64>,
    ) -> Result<serde_json::Value, String> {
        let session = self
            .sessions
            .get(session_id)
            .ok_or_else(|| format!("unknown session: {session_id}"))?;
        let workspace_anchor = harn_vm::agent_sessions::workspace_anchor(session_id);
        let active_prompt = session.host_bridge.is_some();
        let attachable_roles = serde_json::json!(["host_owner"]);
        let mut item = serde_json::json!({
            "sessionId": session_id,
            "cwd": session.cwd.display().to_string(),
            "liveState": live_state,
            "attachableRoles": attachable_roles,
            "currentModeId": session.current_mode_id,
            "activePrompt": active_prompt,
        });
        if let Some(created_at) = harn_vm::agent_sessions::created_at(session_id) {
            item["createdAt"] = serde_json::json!(created_at);
        }
        if let Some(last_event_id) = last_event_id {
            item["lastEventId"] = serde_json::json!(last_event_id);
        }
        if let Some(title) = session.info.title.as_ref() {
            item["title"] = serde_json::json!(title);
        }
        if let Some(anchor) = workspace_anchor.as_ref() {
            item["workspaceAnchor"] = anchor.to_json();
            item["additionalDirectories"] = serde_json::json!(anchor.additional_directories()?);
        } else {
            item["additionalDirectories"] = serde_json::json!([]);
        }

        let mut meta = session.info.meta.clone();
        let mut harn_meta = match meta.remove("harn") {
            Some(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        harn_meta.insert("liveState".to_string(), serde_json::json!(live_state));
        harn_meta.insert(
            "attachableRoles".to_string(),
            item["attachableRoles"].clone(),
        );
        harn_meta.insert(
            "currentModeId".to_string(),
            serde_json::json!(session.current_mode_id),
        );
        harn_meta.insert("activePrompt".to_string(), serde_json::json!(active_prompt));
        if let Some(last_event_id) = last_event_id {
            harn_meta.insert("lastEventId".to_string(), serde_json::json!(last_event_id));
        }
        if let Some(anchor) = workspace_anchor {
            harn_meta.insert("workspaceAnchor".to_string(), anchor.to_json());
        }
        meta.insert("harn".to_string(), serde_json::Value::Object(harn_meta));
        item["_meta"] = serde_json::Value::Object(meta);
        Ok(item)
    }

    pub(super) fn session_matches_list_filters(
        &self,
        session_id: &str,
        session: &Session,
        params: &serde_json::Value,
    ) -> bool {
        if let Some(cwd) = session_cwd_filter(params) {
            let Ok(selected) = resolve_acp_session_cwd(Some(cwd)) else {
                return false;
            };
            let Ok(actual) = session.cwd.canonicalize() else {
                return false;
            };
            if selected != actual {
                return false;
            }
        }
        let live_state = "live";
        let state_filter = session_live_state_filter(params);
        if !live_state_filter_matches(live_state, state_filter.as_deref()) {
            return false;
        }
        let workspace_anchor = harn_vm::agent_sessions::workspace_anchor(session_id);
        workspace_anchor_filter_matches(
            workspace_anchor.as_ref(),
            session_workspace_anchor_filter(params),
        )
    }

    /// Extract the request's `sessionId`/`session_id` parameter, emitting a
    /// JSON-RPC error and returning `None` when it is absent or non-string.
    pub(super) fn session_id_param<'a>(
        &self,
        id: &serde_json::Value,
        params: &'a serde_json::Value,
        method: &str,
    ) -> Option<&'a str> {
        let session_id = params
            .get("sessionId")
            .or_else(|| params.get("session_id"))
            .and_then(serde_json::Value::as_str);
        if session_id.is_none() {
            self.send_error(id, -32602, &format!("{method} requires sessionId"));
        }
        session_id
    }

    pub(super) fn restored_session_id<'a>(
        &self,
        id: &serde_json::Value,
        params: &'a serde_json::Value,
        method: &str,
    ) -> Option<&'a str> {
        let session_id = self.session_id_param(id, params, method)?;

        if !self.sessions.contains_key(session_id) {
            self.send_error(id, -32602, &format!("unknown session: {session_id}"));
            return None;
        }

        match harn_vm::agent_sessions::open_or_create(Some(session_id.to_string())) {
            Ok(_) => Some(session_id),
            Err(error) => {
                self.send_session_open_error(id, &error);
                None
            }
        }
    }

    /// Register a session the live server never saw so its persisted
    /// replay history can be restored into an interactive session. Used
    /// by `session/load` when a client (e.g. the Rust TUI saved-session
    /// picker) attaches a host-saved session after a fresh `harn serve`
    /// start. The in-process channel server spins prompt turns up on
    /// demand, so the restored session is genuinely live — unlike the
    /// WebSocket hub's `expired_replay_only` fallback, which has no
    /// worker to re-attach to.
    pub(super) fn register_restored_session(
        &mut self,
        session_id: &str,
        params: &serde_json::Value,
        environment: harn_vm::security::SessionEnvironment,
    ) -> Result<(), harn_vm::agent_sessions::SessionOpenError> {
        let cwd = self
            .restore_store_scope(params)
            .map_err(
                |error| harn_vm::agent_sessions::SessionOpenError::LineageRejected {
                    session_id: session_id.to_string(),
                    reason: format!("session storage workspace: {error}"),
                },
            )?
            .workspace()
            .to_path_buf();
        self.insert_session(session_id.to_string(), cwd, SessionInfo::default())?;
        // A cold admission replaces prior runtime authority, including a
        // retired host's reanchored state still present on this VM thread.
        harn_vm::agent_sessions::set_workspace_anchor(session_id, None).map_err(|reason| {
            harn_vm::agent_sessions::SessionOpenError::LineageRejected {
                session_id: session_id.to_string(),
                reason,
            }
        })?;
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.environment_policy = environment;
            session.admission_unavailable = true;
        }
        Ok(())
    }

    /// Select the canonical store from a declared cwd and captured host inputs.
    /// Listing and cold admission share this address and workspace boundary.
    pub(super) fn restore_store_scope(
        &self,
        params: &serde_json::Value,
    ) -> Result<harn_vm::SessionStoreScope, AcpSessionProjectRootError> {
        let cwd = params
            .get("cwd")
            .and_then(|value| value.as_str())
            .or_else(|| {
                params
                    .get("_meta")
                    .and_then(|meta| meta.get("harn"))
                    .and_then(|harn| harn.get("cwd"))
                    .and_then(|value| value.as_str())
            });
        let cwd = resolve_acp_session_cwd(cwd)?;
        harn_vm::SessionStoreScope::resolve(&cwd, &self.launcher_environment).map_err(|error| {
            AcpSessionProjectRootError::Invalid {
                cwd: cwd.to_string_lossy().into_owned(),
                detail: error.to_string(),
            }
        })
    }

    pub(super) async fn handle_session_load(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        if !self.validate_protocol_session_options(id, params) {
            return;
        }
        let Some(session_id) = self
            .session_id_param(id, params, "session/load")
            .map(str::to_owned)
        else {
            return;
        };
        let workspace_checkpoint = match Self::parse_workspace_checkpoint(params) {
            Ok(value) => value,
            Err(message) => {
                self.send_error(id, -32602, message);
                return;
            }
        };
        let continuation = match params.get("continuation") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(token)) if !token.is_empty() => Some(token.as_str()),
            Some(_) => {
                self.send_error(id, -32602, "continuation must be a nonempty string");
                return;
            }
        };
        if let (Some(requested), Some(live)) =
            (workspace_checkpoint, self.sessions.get(&session_id))
        {
            if requested != live.workspace_checkpoint {
                self.send_error(
                    id,
                    -32602,
                    "session/load cannot change live workspace checkpoint tracking",
                );
                return;
            }
        }

        // Durable history is not launch authority. A cold load admits a new
        // runnable session, so its host must declare the environment again.
        // Resolved grants and launcher snapshots must never enter the store.
        let environment = if !self.sessions.contains_key(&session_id)
            || params.get("environmentPolicy").is_some()
        {
            let declared = match Self::resolve_session_environment(
                params,
                &self.launcher_environment,
                self.launcher_session_environment,
            ) {
                Ok(environment) => {
                    environment.with_host_inference_boundary(self.host_inference_boundary)
                }
                Err((message, data)) => {
                    self.send_error_with_data(id, -32602, &message, data);
                    return;
                }
            };
            if let Some(live) = self.sessions.get(&session_id) {
                if declared != live.environment_policy {
                    self.send_error_with_data(
                        id,
                        -32602,
                        "session/load cannot change a live session's environment authority",
                        serde_json::json!({"code": "environment_policy.live_mismatch"}),
                    );
                    return;
                }
            }
            Some(declared)
        } else {
            None
        };

        let roots = match self.prepare_session_roots(params, Some(&session_id)) {
            Ok(roots) => roots,
            Err(error) => {
                self.send_root_grant_error(id, error);
                return;
            }
        };
        let cold_admission = !self.sessions.contains_key(&session_id);
        if let Err(error) = flush_session_sinks(&session_id).await {
            self.send_error(
                id,
                -32000,
                &format!("Failed to persist session {session_id} before replay: {error}"),
            );
            return;
        }

        // The observability event log carries this process's live stream, so
        // prefer it while it has the session: it is the freshest view and keeps
        // an in-flight session promptable rather than replay-only.
        let mut replay_events = if self.sessions.contains_key(&session_id) {
            match harn_vm::orchestration::load_agent_session_replay_events(&session_id).await {
                Ok(events) => events,
                Err(error) => {
                    self.send_error(
                        id,
                        -32000,
                        &format!("Failed to replay session {session_id}: {error}"),
                    );
                    return;
                }
            }
        } else {
            Vec::new()
        };

        let mut durable_checkpoint = None;
        if self.sessions.contains_key(&session_id) {
            if let Err(error) = harn_vm::agent_sessions::open_or_create(Some(session_id.clone())) {
                self.send_session_open_error(id, &error);
                return;
            }
        } else {
            // Every cold admission is scoped to the selected canonical store.
            // Process telemetry cannot grant visibility to another workspace.
            let project_root = match self.restore_store_scope(params) {
                Ok(project_root) => project_root,
                Err(error) => {
                    self.send_error(id, -32602, &format!("session/load: {error}"));
                    return;
                }
            };
            // Cold replay owns page buffers and its checkpoint state. Keep its
            // future out of the nested ACP dispatch frame.
            let cached = match continuation {
                Some(token) => match project_root
                    .run(harn_vm::agent_sessions::load_closed_session_continuation(
                        &session_id,
                        token,
                    ))
                    .await
                {
                    Ok(cached) => cached,
                    Err(error) => {
                        self.send_error(
                            id,
                            -32000,
                            &format!("Failed to continue session {session_id}: {error}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            if let Some(cached) = cached {
                durable_checkpoint = cached.last_event_id();
                if let Err(error) = self.register_restored_session(
                    &session_id,
                    params,
                    environment.expect("cold load has declared authority"),
                ) {
                    self.send_session_open_error(id, &error);
                    return;
                }
                if let Err(error) = cached.restore() {
                    self.rollback_session_admission(&session_id);
                    self.send_error(id, -32000, &error);
                    return;
                }
            } else {
                match Box::pin(project_root.run(
                    harn_vm::agent_session_restore::load_canonical_session_replay(
                        project_root.workspace(),
                        &session_id,
                    ),
                ))
                .await
                {
                    Ok(Some(persisted)) => {
                        if let Err(error) = self.register_restored_session(
                            &session_id,
                            params,
                            environment.expect("cold load has declared authority"),
                        ) {
                            self.send_session_open_error(id, &error);
                            return;
                        }
                        if let Err(error) = persisted.restore_transcript(&session_id) {
                            self.rollback_session_admission(&session_id);
                            self.send_error(id, -32000, &error.to_string());
                            return;
                        }
                        durable_checkpoint = persisted.last_event_id;
                        replay_events = persisted.events;
                    }
                    Ok(None) => {
                        // Neither store knows this id: a typo or a stale id, and the
                        // one case where failing loudly is right.
                        self.send_error(id, -32602, &format!("unknown session: {session_id}"));
                        return;
                    }
                    Err(error) => {
                        self.send_error(
                            id,
                            -32000,
                            &format!("Failed to restore session {session_id}: {error}"),
                        );
                        return;
                    }
                }
            }
        }

        if let Err(message) = self.install_session_roots(&session_id, roots).await {
            if cold_admission {
                self.rollback_session_admission(&session_id);
            }
            self.send_error(id, -32000, &message);
            return;
        }

        if let Some(requested) = workspace_checkpoint {
            if let Some(session) = self.sessions.get_mut(&session_id) {
                session.workspace_checkpoint = requested;
            }
        }
        // A restarted host picks up the boundaries an earlier process captured.
        #[cfg(feature = "hostlib")]
        if let Some(session) = self
            .sessions
            .get(&session_id)
            .filter(|session| session.workspace_checkpoint)
        {
            let _scope = session.store_scope.enter();
            if let Ok(harn_hostlib::workspace_checkpoint::Outcome::Ready(resumed)) =
                harn_hostlib::workspace_checkpoint::resume(&session_id, &session.cwd)
            {
                session.checkpoint_tracking.adopt(resumed.boundary_ids);
            }
        }

        // Settle the session's spend before the client reads the row for its
        // header. A session recorded before its row carried the total gets it
        // backfilled from its recorded calls, so every surface reads one
        // number. A failed read leaves the prompt path to retry and fail closed.
        if let Ok(spent) = self.session_llm_spend_usd(&session_id).await {
            if spent > 0.0 {
                if let Some(project_root) = self
                    .sessions
                    .get(&session_id)
                    .map(|session| session.store_scope.clone())
                {
                    let _ = project_root
                        .run(harn_vm::agent_session_spend::record_session_llm_spend_usd(
                            project_root.workspace(),
                            &session_id,
                            spent,
                        ))
                        .await;
                }
            }
        }

        let replay_sink = AcpAgentEventSink::for_replay(self.output.clone());
        for replay_event in &replay_events {
            replay_sink.handle_event(&replay_event.event);
        }
        let replayed: Vec<serde_json::Value> = replay_events
            .iter()
            .map(|event| {
                serde_json::json!({
                    "eventId": event.event_id,
                    "type": serde_json::to_value(&event.event)
                        .ok()
                        .and_then(|value| value.get("type").cloned())
                        .unwrap_or(serde_json::Value::Null),
                })
            })
            .collect();

        let mut result = match self.session_restore_result(&session_id) {
            Ok(result) => result,
            Err(error) => {
                self.send_error(id, -32000, &error);
                return;
            }
        };
        if durable_checkpoint.is_some() {
            result["session"] =
                match self.session_item_json(&session_id, "live", durable_checkpoint) {
                    Ok(item) => item,
                    Err(error) => {
                        self.send_error(id, -32000, &error);
                        return;
                    }
                };
        }
        result["replayed"] = serde_json::json!(replayed);
        self.send_response(id, result);
    }

    pub(super) async fn handle_session_resume(
        &self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        if !self.validate_protocol_session_options(id, params) {
            return;
        }
        let Some(session_id) = self.restored_session_id(id, params, "session/resume") else {
            return;
        };
        let roots = match self.prepare_session_roots(params, Some(session_id)) {
            Ok(roots) => roots,
            Err(error) => {
                self.send_root_grant_error(id, error);
                return;
            }
        };
        if let Err(message) = self.install_session_roots(session_id, roots).await {
            self.send_error(id, -32000, &message);
            return;
        }
        let result = match self.session_restore_result(session_id) {
            Ok(result) => result,
            Err(error) => {
                self.send_error(id, -32000, &error);
                return;
            }
        };
        self.send_response(id, result);
    }

    pub(super) fn set_session_mode(
        &mut self,
        session_id: &str,
        mode_id: &str,
    ) -> Result<bool, String> {
        if !modes::is_known(mode_id) {
            return Err(format!(
                "Unknown mode '{mode_id}'. Available: {}",
                modes::known_mode_ids().join(", ")
            ));
        }
        let Some(session) = self.sessions.get_mut(session_id) else {
            return Err(format!("Unknown session: {session_id}"));
        };
        if session.current_mode_id == mode_id {
            return Ok(false);
        }
        session.current_mode_id = mode_id.to_string();
        Ok(true)
    }

    /// Pin (or clear, with `None`) the LLM model selector for `session_id`.
    /// Returns `Ok(true)` when the value changed so callers can decide
    /// whether to broadcast a `config_option_update` notification.
    ///
    /// The harn-vm session is auto-created if it doesn't exist yet (e.g.
    /// when a client pins a model before its first prompt), keeping
    /// the wire surface order-independent.
    pub(super) fn set_session_model(
        &mut self,
        session_id: &str,
        model: Option<String>,
    ) -> Result<bool, String> {
        if !self.sessions.contains_key(session_id) {
            return Err(format!("Unknown session: {session_id}"));
        }
        if !harn_vm::agent_sessions::exists(session_id) {
            harn_vm::agent_sessions::open_or_create(Some(session_id.to_string()))
                .map_err(|error| error.to_string())?;
        }
        harn_vm::agent_sessions::set_pinned_model(session_id, model)
    }

    /// Read the currently pinned model for `session_id`, if any. Returns
    /// `None` for unknown sessions or sessions running on the ambient
    /// default — both are indistinguishable on the wire.
    pub(super) fn pinned_model(&self, session_id: &str) -> Option<String> {
        harn_vm::agent_sessions::pinned_model(session_id)
    }

    /// Pin (or clear) the provider-aware reasoning policy for `session_id`.
    pub(super) fn set_session_reasoning_policy(
        &mut self,
        session_id: &str,
        policy: Option<String>,
    ) -> Result<bool, String> {
        if !self.sessions.contains_key(session_id) {
            return Err(format!("Unknown session: {session_id}"));
        }
        if !harn_vm::agent_sessions::exists(session_id) {
            harn_vm::agent_sessions::open_or_create(Some(session_id.to_string()))
                .map_err(|error| error.to_string())?;
        }
        harn_vm::agent_sessions::set_pinned_reasoning_policy(session_id, policy)
    }

    pub(super) fn pinned_reasoning_policy(&self, session_id: &str) -> Option<String> {
        harn_vm::agent_sessions::pinned_reasoning_policy(session_id)
    }

    pub(super) fn session_budget_config_value(&self, session_id: &str) -> Option<String> {
        match &self.sessions.get(session_id)?.budget {
            SessionBudget::Inherit => None,
            SessionBudget::Unlimited => Some(modes::BUDGET_OFF_VALUE.to_string()),
            SessionBudget::Custom(spec) => Some(budget_config_value(spec)),
        }
    }

    pub(super) fn config_options_for_session(
        &self,
        session_id: &str,
        mode_id: &str,
    ) -> serde_json::Value {
        let budget_value = self.session_budget_config_value(session_id);
        modes::config_options_state(
            mode_id,
            self.pinned_model(session_id).as_deref(),
            self.pinned_reasoning_policy(session_id).as_deref(),
            budget_value.as_deref(),
        )
    }

    pub(super) fn set_session_budget(
        &mut self,
        session_id: &str,
        budget: SessionBudget,
    ) -> Result<bool, String> {
        let Some(session) = self.sessions.get_mut(session_id) else {
            return Err(format!("Unknown session: {session_id}"));
        };
        if session.budget == budget {
            return Ok(false);
        }
        if let Some(quota) = &self.machine_spend_quota {
            let effective = match &budget {
                SessionBudget::Inherit => self.default_budget.clone().unwrap_or_default(),
                SessionBudget::Unlimited => BudgetSpec::default(),
                SessionBudget::Custom(spec) => spec.clone(),
            };
            quota
                .record_session_budget_update(
                    session_id,
                    "authenticated-acp-client",
                    harn_vm::llm::BudgetCeilingUpdate::from_ceiling(effective.llm_cost_usd),
                    harn_vm::llm::BudgetCeilingUpdate::from_ceiling(effective.llm_tokens),
                )
                .map_err(|error| error.to_string())?;
        }
        session.budget = budget;
        Ok(true)
    }

    pub(super) fn emit_current_mode_update(&self, session_id: &str, mode_id: &str) {
        self.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "current_mode_update",
                    "currentModeId": mode_id,
                    "modeId": mode_id,
                },
            }),
        );
    }

    pub(super) fn emit_config_option_update(&self, session_id: &str, mode_id: &str) {
        self.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "config_option_update",
                    "configOptions": self.config_options_for_session(session_id, mode_id),
                },
            }),
        );
    }

    #[cfg(feature = "hostlib")]
    pub(super) fn emit_staged_writes_update(&self, session_id: &str) {
        let Ok(status) = harn_hostlib::fs::staged_status(session_id) else {
            return;
        };
        let mut update = bridge::progress_update(
            "fs_staging",
            "staged writes pending",
            Some(status.pending_writes.len() as i64),
            None,
            None,
        );
        let pending_writes = status
            .pending_writes
            .iter()
            .map(harn_hostlib::fs::PendingWrite::event_summary)
            .collect::<Vec<_>>();
        events::merge_harn_meta(
            &mut update,
            staged_writes::harn_meta(
                pending_writes.len(),
                status.total_bytes_pending,
                &pending_writes,
            ),
        );
        self.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": session_id,
                "update": update,
            }),
        );
    }
}
