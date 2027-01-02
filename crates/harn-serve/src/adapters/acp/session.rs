use super::*;

impl AcpServer {
    pub(super) async fn handle_session_new(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        if !self.validate_protocol_session_options(id, params) {
            return;
        }
        let workspace_checkpoint = match Self::parse_workspace_checkpoint(params) {
            Ok(value) => value.unwrap_or(false),
            Err(message) => {
                self.send_error(id, -32602, message);
                return;
            }
        };
        let roots = match self.prepare_session_roots(params, None) {
            Ok(roots) => roots,
            Err(error) => {
                self.send_root_grant_error(id, error);
                return;
            }
        };
        let cwd = roots.anchor().primary.clone();

        // Resolve the declared environment policy at the launch
        // boundary, snapshotting the server environment for env-source grants.
        // A malformed config or rejected launch fails the session loudly.
        let environment_policy = match Self::resolve_session_environment(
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

        // Say which policy applied and who chose it, so a launcher-stated
        // policy is visible to the client that relied on it.
        let environment_policy_json = serde_json::json!({
            "kind": environment_policy.kind().as_str(),
            "source": if params.get("environmentPolicy").is_some() { "client" } else { "launcher" },
        });
        let session_id = self.next_session_id();
        if let Err(error) = self.insert_session(session_id.clone(), cwd, SessionInfo::default()) {
            self.send_session_open_error(id, &error);
            return;
        }
        if let Some(session) = self.sessions.get_mut(&session_id) {
            session.environment_policy = environment_policy;
            session.workspace_checkpoint = workspace_checkpoint;
        }
        if let Err(message) = self.install_session_roots(&session_id, roots).await {
            self.rollback_session_admission(&session_id);
            self.send_error(id, -32000, &message);
            return;
        }
        let session = match self.session_item_json(&session_id, "live", None) {
            Ok(session) => session,
            Err(error) => {
                self.rollback_session_admission(&session_id);
                self.send_error(id, -32000, &error);
                return;
            }
        };

        self.send_response(
            id,
            serde_json::json!({
                "sessionId": session_id,
                "session": session,
                "workspaceCheckpointTracking": workspace_checkpoint,
                "environmentPolicy": environment_policy_json,
                "modes": modes::session_mode_state(modes::DEFAULT_MODE_ID),
                "configOptions": self.config_options_for_session(&session_id, modes::DEFAULT_MODE_ID),
            }),
        );

        self.emit_available_commands(&session_id);
    }

    pub(super) fn parse_workspace_checkpoint(
        params: &serde_json::Value,
    ) -> Result<Option<bool>, &'static str> {
        let value = match params.get("workspaceCheckpoint") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(enabled)) => Some(*enabled),
            Some(_) => return Err("workspaceCheckpoint must be a boolean"),
        };
        #[cfg(not(feature = "hostlib"))]
        if value == Some(true) {
            return Err("workspaceCheckpoint requires the hostlib feature");
        }
        Ok(value)
    }

    /// Parse and launch the `environmentPolicy` block at a runnable session
    /// admission boundary. Omission is refused. Env-source grants are snapshotted from
    /// the server environment here, at the launch boundary.
    ///
    /// Omission once selected `inherited`, which returns the launcher snapshot
    /// whole and skips [`ENV_ALLOWLIST`] entirely. That is the wrong default
    /// for this surface specifically: an ACP session runs an agent, and the
    /// child processes it spawns execute model-authored tool calls. An
    /// operator shell routinely carries credential-shaped variables for
    /// services the agent's task has nothing to do with, and a denied egress
    /// does not stop a child from reading its own environment and writing a
    /// value into the workspace or a transcript.
    ///
    /// Moving that default to the allowlist fixed the exposure and created a
    /// second problem, which is why omission is now refused rather than
    /// defaulted either way. A client that said nothing got `inherited` one
    /// day and `isolated` the next, with no signal at either end: the session
    /// opened, the run completed, and the only trace was work that quietly
    /// stopped happening. That cost a release (harn#8566). No default can fix
    /// it, because the hazard is not which default is chosen; it is that the
    /// meaning of silence belongs to this side of the wire and can move under
    /// a client that never wrote it down.
    ///
    /// So the launcher's environment is a decision the client states. All
    /// three kinds stay reachable and none of them is what happens when a
    /// client says nothing.
    ///
    /// The one exception is a statement the operator made at launch
    /// (`launcher_stated`). Standard ACP editors have no way to send this
    /// extension field, and a launch flag is written down on this side just
    /// as explicitly, so it cannot drift under anyone. Without it, omission
    /// is still refused.
    ///
    /// [`ENV_ALLOWLIST`]: harn_vm::security::ENV_ALLOWLIST
    pub(super) fn resolve_session_environment(
        params: &serde_json::Value,
        launcher_environment: &harn_vm::security::LauncherEnvironment,
        launcher_stated: Option<harn_vm::security::EnvironmentPolicyKind>,
    ) -> Result<harn_vm::security::SessionEnvironment, (String, serde_json::Value)> {
        let Some(raw) = params.get("environmentPolicy") else {
            let Some(kind) = launcher_stated else {
                return Err(Self::missing_environment_policy());
            };
            return launcher_environment
                .launch(kind, Vec::new())
                .map_err(|error| (error.to_string(), error.to_json()));
        };
        let config: AcpSessionEnvironmentConfig =
            serde_json::from_value(raw.clone()).map_err(|error| {
                let message =
                    format!("[environment_policy.invalid] invalid environment policy: {error}");
                (
                    message.clone(),
                    serde_json::json!({
                        "code": "environment_policy.invalid",
                        "message": message,
                    }),
                )
            })?;
        let environment = launcher_environment
            .launch(config.kind, config.grants)
            .map_err(|error| (error.to_string(), error.to_json()))?;
        Ok(environment)
    }

    /// The refusal for a runnable session admission with no environment policy.
    ///
    /// It names the field and every accepted value, because the client that
    /// hits this is by definition one that never thought about the field, and
    /// a refusal that only says "missing" sends them to the source to find out
    /// what to put there. The accepted values come from
    /// [`EnvironmentPolicyKind`] rather than a literal list, so a fourth kind
    /// cannot be added without this message learning about it.
    ///
    /// [`EnvironmentPolicyKind`]: harn_vm::security::EnvironmentPolicyKind
    fn missing_environment_policy() -> (String, serde_json::Value) {
        use harn_vm::security::EnvironmentPolicyKind;

        let accepted = [
            EnvironmentPolicyKind::Inherited,
            EnvironmentPolicyKind::Isolated,
            EnvironmentPolicyKind::Granted,
        ];
        let names: Vec<&'static str> = accepted.iter().map(|kind| kind.as_str()).collect();
        let message = format!(
            "[environment_policy.missing] runnable session admission requires `environmentPolicy`: \
             state `kind` as one of {}. Omission is refused rather than defaulted, \
             so that what a session's children can read never depends on this \
             server's default.",
            names.join(", ")
        );
        (
            message.clone(),
            serde_json::json!({
                "code": "environment_policy.missing",
                "message": message,
                "field": "environmentPolicy",
                "accepted": names,
            }),
        )
    }

    pub(super) fn ensure_workspace_anchor(
        &self,
        session_id: &str,
    ) -> Result<harn_vm::workspace_anchor::WorkspaceAnchor, String> {
        if let Some(anchor) = harn_vm::agent_sessions::workspace_anchor(session_id) {
            return Ok(anchor);
        }
        let Some(session) = self.sessions.get(session_id) else {
            return Err(format!("Unknown session: {session_id}"));
        };
        let anchor = harn_vm::workspace_anchor::WorkspaceAnchor {
            primary: session.cwd.clone(),
            additional_roots: Vec::new(),
            anchored_at: now_rfc3339(),
        };
        harn_vm::agent_sessions::set_workspace_anchor(session_id, Some(anchor.clone()))?;
        Ok(anchor)
    }

    pub(super) fn handle_harn_session_workspace_roots(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        let Some(session_id) = session_id_param(params) else {
            self.send_error(id, -32602, "Missing session_id");
            return;
        };
        let anchor = match self.ensure_workspace_anchor(&session_id) {
            Ok(anchor) => anchor,
            Err(message) => {
                self.send_error(id, -32602, &message);
                return;
            }
        };
        self.send_response(
            id,
            serde_json::json!({
                "sessionId": session_id,
                "workspaceAnchor": anchor.to_json(),
            }),
        );
    }

    pub(super) async fn handle_harn_session_add_root(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        let Some(session_id) = session_id_param(params) else {
            self.send_error(id, -32602, "Missing session_id");
            return;
        };
        if self
            .sessions
            .get(&session_id)
            .is_some_and(|session| session.concurrent_control.prompt_is_active())
        {
            self.send_error(
                id,
                -32602,
                "workspace roots cannot change during an active prompt",
            );
            return;
        }
        if let Err(message) = self.ensure_workspace_anchor(&session_id) {
            self.send_error(id, -32602, &message);
            return;
        }
        let Some(path) =
            string_param(params, "path", "path").or_else(|| string_param(params, "root", "root"))
        else {
            self.send_error(id, -32602, "Missing path");
            return;
        };
        let mount_mode = match mount_mode_param(params) {
            Ok(mount_mode) => mount_mode,
            Err(message) => {
                self.send_error(id, -32602, &message);
                return;
            }
        };
        let reason = string_param(params, "reason", "reason");
        // An idle session runs no prompt, so no execution policy is current:
        // measure against the one its next turn's children would run under.
        let policy = self.sessions.get(&session_id).and_then(|session| {
            super::modes::policy_for_mode(&session.current_mode_id, &self.sandbox)
        });
        let scope = self.sessions[&session_id].store_scope.clone();
        let mounted_at = match Box::pin(harn_vm::stdlib::add_workspace_root_persisted(
            &session_id,
            &path,
            mount_mode,
            reason,
            policy.as_ref(),
            &scope,
        ))
        .await
        {
            Ok(mounted_at) => mounted_at,
            Err(message) => {
                self.send_error(id, -32602, &message);
                return;
            }
        };
        let workspace_anchor = harn_vm::agent_sessions::workspace_anchor(&session_id)
            .map(|anchor| anchor.to_json())
            .unwrap_or(serde_json::Value::Null);
        self.send_response(
            id,
            serde_json::json!({
                "sessionId": session_id,
                "mountedAt": mounted_at,
                "workspaceAnchor": workspace_anchor,
            }),
        );
    }

    pub(super) fn handle_harn_session_reanchor(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        let Some(session_id) = session_id_param(params) else {
            self.send_error(id, -32602, "Missing session_id");
            return;
        };
        if let Err(message) = self.ensure_workspace_anchor(&session_id) {
            self.send_error(id, -32602, &message);
            return;
        }
        let Some(path) = string_param(params, "path", "path")
            .or_else(|| string_param(params, "primary", "primary"))
        else {
            self.send_error(id, -32602, "Missing path");
            return;
        };
        let compact = params
            .get("compact")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if compact {
            self.send_error(
                id,
                -32602,
                "harn.session_reanchor does not support compact yet",
            );
            return;
        }
        let carry_transcript = params
            .get("carryTranscript")
            .or_else(|| params.get("carry_transcript"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        if !carry_transcript {
            self.send_error(
                id,
                -32602,
                "harn.session_reanchor does not support carryTranscript=false yet",
            );
            return;
        }
        let reason = string_param(params, "reason", "reason");
        let next_project_root = session_project_root_for_cwd(&PathBuf::from(&path));
        if let Err(message) = self.ensure_session_root_can_move(&session_id, &next_project_root) {
            self.send_error(id, -32602, &message);
            return;
        }
        let anchor = harn_vm::workspace_anchor::WorkspaceAnchor {
            primary: PathBuf::from(path),
            additional_roots: Vec::new(),
            anchored_at: now_rfc3339(),
        };
        let outcome = match harn_vm::agent_sessions::reanchor_session(
            &session_id,
            anchor,
            carry_transcript,
            false,
            reason,
        ) {
            Ok(outcome) => outcome,
            Err(message) => {
                self.send_error(id, -32602, &message);
                return;
            }
        };
        if let Err(message) = self.sync_session_root_from_workspace_anchor(&session_id) {
            self.send_error(id, -32602, &message);
            return;
        }
        self.send_response(
            id,
            serde_json::json!({
                "sessionId": session_id,
                "changed": outcome.changed,
                "previousWorkspaceAnchor": outcome.previous.map(|anchor| anchor.to_json()),
                "workspaceAnchor": outcome.current.to_json(),
            }),
        );
    }

    pub(super) fn ensure_session_root_can_move(
        &self,
        session_id: &str,
        next_project_root: &Path,
    ) -> Result<(), String> {
        let Some(session) = self.sessions.get(session_id) else {
            return Err(format!("Unknown session: {session_id}"));
        };
        if session.project_root.as_path() == next_project_root {
            return Ok(());
        }
        #[cfg(feature = "hostlib")]
        {
            let status = harn_hostlib::fs::staged_status(session_id).map_err(|error| {
                format!("failed to inspect staged filesystem state for {session_id}: {error}")
            })?;
            if !status.pending_writes.is_empty() {
                return Err(format!(
                    "cannot change session project root with {} staged filesystem change(s) pending; commit or discard staged changes first",
                    status.pending_writes.len()
                ));
            }
        }
        Ok(())
    }

    pub(super) fn sync_session_root_from_workspace_anchor(
        &mut self,
        session_id: &str,
    ) -> Result<(), String> {
        let Some(anchor) = harn_vm::agent_sessions::workspace_anchor(session_id) else {
            return Ok(());
        };
        let next_cwd = anchor.primary;
        let next_project_root = session_project_root_for_cwd(&next_cwd);
        let needs_update = match self.sessions.get(session_id) {
            // The running VM, checkpoints and responder retain the turn's root.
            // Apply the latest anchor together before the next turn binds them.
            Some(session) if session.host_bridge.is_some() => return Ok(()),
            Some(session) => session.cwd != next_cwd || session.project_root != next_project_root,
            None => return Err(format!("Unknown session: {session_id}")),
        };
        if !needs_update {
            return Ok(());
        }
        self.ensure_session_root_can_move(session_id, &next_project_root)?;
        let Some(session) = self.sessions.get_mut(session_id) else {
            return Err(format!("Unknown session: {session_id}"));
        };
        session.cwd = next_cwd;
        session.project_root = next_project_root;
        #[cfg(feature = "hostlib")]
        harn_hostlib::fs::configure_session_root(session_id, &session.project_root);
        self.sync_session_workspace_warm(session_id);
        Ok(())
    }

    /// Read the configured pipeline source for `session_id`. Returns
    /// `None` for inline-prompt sessions (no `--pipeline`) and on read
    /// error — the regular prompt path will surface the error to the
    /// client at execution time.
    pub(super) fn read_pipeline_source(&self, session_id: &str) -> Option<String> {
        let pipeline_path = self.pipeline.as_deref()?;
        let cwd = &self.sessions.get(session_id)?.cwd;
        let full_path = if std::path::Path::new(pipeline_path).is_absolute() {
            PathBuf::from(pipeline_path)
        } else {
            cwd.join(pipeline_path)
        };
        std::fs::read_to_string(&full_path).ok()
    }

    /// Discover and emit `available_commands_update` if the command set
    /// has changed since the last emission for this session.
    pub(super) fn emit_available_commands(&mut self, session_id: &str) {
        let Some(source) = self.read_pipeline_source(session_id) else {
            return;
        };
        self.refresh_advertised_commands(session_id, &source);
    }

    /// Hot-reload variant of [`Self::emit_available_commands`] that uses
    /// pre-loaded source instead of re-reading from disk. Driven from
    /// `handle_session_prompt` on every prompt so editor changes between
    /// prompts propagate to the client without a restart.
    pub(super) fn refresh_advertised_commands(&mut self, session_id: &str, source: &str) {
        let commands = discover_commands(source);
        let Some(session) = self.sessions.get_mut(session_id) else {
            return;
        };
        if session.advertised_commands == commands {
            return;
        }
        session.advertised_commands = commands.clone();
        self.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": render_available_commands(&commands),
                },
            }),
        );
    }

    pub(super) fn emit_session_info_update(&self, session_id: &str, info: &SessionInfo) {
        self.send_notification(
            "session/update",
            session_info_update_params(session_id, info.title.as_deref(), &info.meta),
        );
    }

    pub(super) fn begin_profile_turn(&mut self, session_id: &str) -> u64 {
        if !self.profile.is_enabled() {
            return 0;
        }
        let Some(session) = self.sessions.get_mut(session_id) else {
            return 0;
        };
        session.profile_turn += 1;
        harn_vm::tracing::set_tracing_enabled(true);
        session.profile_turn
    }

    pub(super) fn finish_profile_turn(&self, session_id: &str, turn: u64) {
        if turn == 0 || !self.profile.is_enabled() {
            return;
        }
        let spans = harn_vm::tracing::take_spans();
        let rollup = harn_vm::profile::build(&spans);
        if self.profile.text {
            eprintln!("[harn] ACP profile session={session_id} turn={turn}");
            eprint!("{}", harn_vm::profile::render(&rollup));
        }
        if let Some(path) = self.profile.json_path.as_ref() {
            if let Err(error) = append_profile_json_line(path, session_id, turn, &rollup) {
                eprintln!("warning: failed to write ACP profile: {error}");
            }
        }
    }

    pub(super) fn handle_canonical_history_boundaries<'a>(
        &'a self,
        id: &'a serde_json::Value,
        params: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<impl std::future::Future<Output = ()> + 'a>> {
        // Allocate at the handler boundary: boxing at the dispatch call site
        // still constructs this store future in the shared router's frame.
        Box::pin(async move {
            let Some(session_id) = session_id_param(params) else {
                self.send_error(id, -32602, "Missing session_id");
                return;
            };
            let Some(session) = self.sessions.get(&session_id) else {
                self.send_error(id, -32602, &format!("Unknown session: {session_id}"));
                return;
            };
            let root = session.store_scope.workspace();
            let opened = {
                let _scope = session.store_scope.enter();
                harn_vm::open_canonical_store(root)
            };
            let store = match opened {
                Ok(store) => store,
                Err(error) => {
                    self.send_error(id, -32000, &error.to_string());
                    return;
                }
            };
            match harn_vm::agent_sessions::canonical_history_boundaries(&store, root, &session_id)
                .await
            {
                Ok(boundaries) => self.send_response(
                    id,
                    serde_json::to_value(boundaries).expect("canonical boundaries serialize"),
                ),
                Err(error) => self.send_error(id, -32000, &error.to_string()),
            }
        })
    }

    pub(super) fn handle_session_fork<'a>(
        &'a mut self,
        id: &'a serde_json::Value,
        params: &'a serde_json::Value,
    ) -> std::pin::Pin<Box<impl std::future::Future<Output = ()> + 'a>> {
        Box::pin(async move {
            if !self.validate_protocol_session_options(id, params) {
                return;
            }
            let src_id = session_id_param(params);
            let Some(src_id) = src_id else {
                self.send_error(id, -32602, "Missing session_id");
                return;
            };
            let inherit_checkpoint = match params.get("inheritWorkspaceCheckpoint") {
                None => false,
                Some(serde_json::Value::Bool(value)) => *value,
                Some(_) => {
                    self.send_error(id, -32602, "inheritWorkspaceCheckpoint must be a boolean");
                    return;
                }
            };
            if let Err(error) = self.prompt_admission(&src_id) {
                self.send_error(id, -32602, &error);
                return;
            }
            let Some(src_cwd) = self
                .sessions
                .get(&src_id)
                .map(|session| session.cwd.clone())
            else {
                self.send_error(id, -32602, &format!("Unknown session: {src_id}"));
                return;
            };

            if !harn_vm::agent_sessions::exists(&src_id) {
                if let Err(error) = harn_vm::agent_sessions::open_or_create(Some(src_id.clone())) {
                    self.send_session_open_error(id, &error);
                    return;
                }
            }

            if params.get("keep_first").is_some() || params.get("keepFirst").is_some() {
                self.send_error(id, -32602, "session/fork requires an acknowledged canonical boundary; message counts are not history positions");
                return;
            }
            let boundary = match params.get("canonicalBoundary") {
                Some(value) => match serde_json::from_value::<
                    harn_vm::agent_sessions::CanonicalSessionBoundary,
                >(value.clone())
                {
                    Ok(boundary) => Some(boundary),
                    Err(error) => {
                        self.send_error(id, -32602, &format!("Invalid canonicalBoundary: {error}"));
                        return;
                    }
                },
                None => None,
            };
            let dst_id = params
                .get("id")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            if let Some(dst_id) = dst_id.as_deref() {
                if self.sessions.contains_key(dst_id) {
                    self.send_error(id, -32602, &format!("Session already exists: {dst_id}"));
                    return;
                }
                if harn_vm::agent_sessions::exists(dst_id) {
                    self.send_error(id, -32602, &format!("Session already exists: {dst_id}"));
                    return;
                }
            }
            let branch_name = params
                .get("branch_name")
                .and_then(|value| value.as_str())
                .map(str::to_string);

            let parent_environment = self
                .sessions
                .get(&src_id)
                .map(|session| session.environment_policy.clone())
                .unwrap_or_else(harn_vm::security::SessionEnvironment::inherited);
            let child_environment = match params.get("environmentPolicy") {
                None => parent_environment,
                Some(raw) => {
                    let config: AcpSessionEnvironmentConfig =
                        match serde_json::from_value(raw.clone()) {
                            Ok(config) => config,
                            Err(error) => {
                                let message = format!(
                            "[environment_policy.invalid] invalid child environment policy: {error}"
                        );
                                self.send_error_with_data(
                                    id,
                                    -32602,
                                    &message,
                                    serde_json::json!({
                                        "code": "environment_policy.invalid",
                                        "message": message,
                                    }),
                                );
                                return;
                            }
                        };
                    match parent_environment.narrow(config.kind, config.grants) {
                        Ok(environment) => environment,
                        Err(error) => {
                            self.send_error_with_data(
                                id,
                                -32602,
                                &error.to_string(),
                                error.to_json(),
                            );
                            return;
                        }
                    }
                }
            };

            let scope = self
                .sessions
                .get(&src_id)
                .expect("validated source session")
                .store_scope
                .clone();
            let root = scope.workspace();
            let opened = {
                let _scope = scope.enter();
                harn_vm::open_canonical_store(root)
            };
            let store = match opened {
                Ok(store) => store,
                Err(error) => {
                    self.send_error(id, -32000, &error.to_string());
                    return;
                }
            };
            let new_session_id = harn_vm::agent_sessions::fork_canonical_retained(
                &store, root, &src_id, boundary, dst_id,
            )
            .await;
            let (new_session_id, source_boundary, retention) = match new_session_id {
                Ok(Some((fork, retention))) => (fork.session_id, fork.source_boundary, retention),
                Ok(None) => {
                    self.send_error(id, -32000, &format!("Failed to fork session: {src_id}"));
                    return;
                }
                Err(harn_vm::agent_sessions::CanonicalForkError::Admission(error)) => {
                    self.send_session_open_error(id, &error);
                    return;
                }
                Err(error) => {
                    self.send_error(id, -32000, &error.to_string());
                    return;
                }
            };

            let mut meta = serde_json::Map::new();
            meta.insert("state".to_string(), serde_json::json!("forked"));
            meta.insert("parent_id".to_string(), serde_json::json!(src_id));
            meta.insert(
                "canonical_boundary".to_string(),
                serde_json::json!(source_boundary),
            );
            if let Some(branch_name) = &branch_name {
                meta.insert("branch_name".to_string(), serde_json::json!(branch_name));
            }
            let info = SessionInfo {
                title: branch_name,
                meta,
            };

            let parent_mode_id = self
                .sessions
                .get(&src_id)
                .map(|session| session.current_mode_id.clone())
                .unwrap_or_else(|| modes::DEFAULT_MODE_ID.to_string());
            let parent_budget = self
                .sessions
                .get(&src_id)
                .map(|session| session.budget.clone())
                .unwrap_or_default();
            let parent_admission = self
                .sessions
                .get(&src_id)
                .and_then(|session| session.admission.clone());
            let admission_unavailable = self
                .sessions
                .get(&src_id)
                .is_none_or(|session| session.admission_unavailable);
            let workspace_checkpoint = self
                .sessions
                .get(&src_id)
                .is_some_and(|session| session.workspace_checkpoint);
            // A fork is the same session lineage: it inherits the parent's
            // environment policy (and thus its grants), not a fresh legacy env.
            let cancellation = self.register_session_cancellation(&new_session_id);
            let concurrent_control = ConcurrentSessionControl::for_session(cancellation.clone());
            self.concurrent_controls
                .register(&new_session_id, concurrent_control.clone());
            let fork_cwd = harn_vm::agent_sessions::workspace_anchor(&new_session_id)
                .map(|anchor| anchor.primary)
                .unwrap_or(src_cwd);
            #[cfg(feature = "hostlib")]
            let checkpoint_root = fork_cwd.clone();
            let project_root = session_project_root_for_cwd(&fork_cwd);
            self.track_known_session(&new_session_id);
            self.sessions.insert(
                new_session_id.clone(),
                Session {
                    _retention: retention,
                    cwd: fork_cwd,
                    project_root,
                    store_scope: scope.clone(),
                    workspace_checkpoint,
                    checkpoint_tracking: super::checkpoint_tracking::CheckpointTracking::default(),
                    cancellation,
                    host_bridge: None,
                    inject_state: concurrent_control.inject_state.clone(),
                    concurrent_control,
                    info: info.clone(),
                    advertised_commands: Vec::new(),
                    current_mode_id: parent_mode_id.clone(),
                    budget: parent_budget,
                    admission: parent_admission,
                    admission_unavailable,
                    profile_turn: 0,
                    environment_policy: child_environment,
                    workspace_warm_root: None,
                },
            );
            self.sync_session_workspace_warm(&new_session_id);
            self.emit_session_info_update(&new_session_id, &info);
            self.emit_available_commands(&new_session_id);
            let mut response = serde_json::json!({
                "sessionId": new_session_id,
                "state": "forked",
                "parent_id": src_id,
                "canonicalBoundary": source_boundary,
                "modes": modes::session_mode_state(&parent_mode_id),
                "configOptions": self.config_options_for_session(&new_session_id, &parent_mode_id),
            });
            if inherit_checkpoint {
                #[cfg(feature = "hostlib")]
                let checkpoint = match harn_hostlib::workspace_checkpoint::fork_session(
                    &src_id,
                    &new_session_id,
                    &checkpoint_root,
                ) {
                    Ok(outcome) => {
                        serde_json::to_value(outcome).expect("checkpoint result serializes")
                    }
                    Err(error) => {
                        serde_json::json!({"available": false, "reason": "fork_failed", "detail": error.to_string()})
                    }
                };
                #[cfg(not(feature = "hostlib"))]
                let checkpoint =
                    serde_json::json!({"available": false, "reason": "hostlib_unavailable"});
                response["workspaceCheckpoint"] = checkpoint;
            }
            // Copy identities after the checkpoint snapshot. A concurrent
            // injection can then add a conservative extra identity, but can
            // never leave a copied boundary without its reserved identity.
            let tracking = self
                .sessions
                .get(&src_id)
                .map(|session| session.checkpoint_tracking.fork(inherit_checkpoint))
                .unwrap_or_default();
            self.sessions
                .get_mut(&new_session_id)
                .expect("fork session")
                .checkpoint_tracking = tracking;
            self.send_response(id, response);
        })
    }

    pub(super) async fn handle_session_truncate(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
    ) {
        let Some(session_id) = session_id_param(params) else {
            self.send_error(id, -32602, "Missing sessionId");
            return;
        };
        let keep_first =
            match nonnegative_usize_param(params, &["keepFirst", "keep_first"], "keepFirst") {
                Ok(value) => value,
                Err(message) => {
                    self.send_error(id, -32602, &message);
                    return;
                }
            };
        let message_id = params.get("messageId").and_then(|value| value.as_str());
        let before_message_id = params
            .get("beforeMessageId")
            .and_then(|value| value.as_str());
        let places = [
            keep_first.is_some(),
            message_id.is_some(),
            before_message_id.is_some(),
        ];
        if places.into_iter().filter(|given| *given).count() != 1 {
            let message = "Pass one of keepFirst, messageId and beforeMessageId";
            self.send_error(id, -32602, message);
            return;
        }
        let Some(cancellation) = self
            .sessions
            .get(&session_id)
            .map(|session| session.cancellation.clone())
        else {
            self.send_error(id, -32602, &format!("Unknown session: {session_id}"));
            return;
        };

        if keep_first.is_some() {
            cancellation.cancel();
        }
        if !harn_vm::agent_sessions::exists(&session_id) {
            if let Err(error) = harn_vm::agent_sessions::open_or_create(Some(session_id.clone())) {
                self.send_session_open_error(id, &error);
                return;
            }
        }
        let scope = self
            .sessions
            .get(&session_id)
            .expect("validated session")
            .store_scope
            .clone();
        let opened = {
            let _scope = scope.enter();
            harn_vm::open_canonical_store(scope.workspace())
        };
        let store = match opened {
            Ok(store) => store,
            Err(error) => {
                self.send_error(id, -32000, &error.to_string());
                return;
            }
        };
        let Some(store_dir) = store.path().parent() else {
            self.send_error(
                id,
                -32000,
                "canonical transcript store has no parent directory",
            );
            return;
        };
        let truncated = match (message_id, before_message_id) {
            (_, Some(message_id)) => {
                harn_vm::agent_sessions::truncate_before_message(
                    &store,
                    store_dir,
                    &session_id,
                    message_id,
                )
                .await
            }
            (Some(message_id), None) => {
                harn_vm::agent_sessions::remove_unanswered_prompt(
                    &store,
                    store_dir,
                    &session_id,
                    message_id,
                )
                .await
            }
            (None, None) => {
                harn_vm::agent_sessions::truncate_canonical(
                    &store,
                    store_dir,
                    &session_id,
                    keep_first.unwrap_or_default(),
                )
                .await
            }
        };
        let result = match truncated {
            Ok(Some(result)) => result,
            Ok(None) => {
                self.send_error(
                    id,
                    -32000,
                    &format!("Failed to truncate session: {session_id}"),
                );
                return;
            }
            Err(error) => {
                self.send_error(id, -32000, &error.to_string());
                return;
            }
        };

        let mut update = serde_json::json!({
            "sessionUpdate": "session_truncated",
            "keptTurnCount": result.kept_turn_count,
            "removedTurnCount": result.removed_turn_count,
            "newTipTurnId": result.new_tip_turn_id,
        });
        if let Some(reason) = params.get("reason").and_then(|value| value.as_str()) {
            update["reason"] = serde_json::json!(reason);
        }
        self.send_notification(
            "session/update",
            serde_json::json!({
                "sessionId": session_id,
                "update": update,
            }),
        );
        self.send_response(
            id,
            serde_json::json!({
                "sessionId": session_id,
                "keptTurnCount": result.kept_turn_count,
                "removedTurnCount": result.removed_turn_count,
                "newTipTurnId": result.new_tip_turn_id,
            }),
        );
    }
}

/// Build the `session_info_update` notification body.
///
/// Free-standing so the fork path and the store-change observer emit the same
/// frame. A second construction site is how a client ends up handling two
/// shapes for one update kind.
pub(super) fn session_info_update_params(
    session_id: &str,
    title: Option<&str>,
    meta: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut update = serde_json::json!({
        "sessionUpdate": "session_info_update",
    });
    if let Some(title) = title {
        update["title"] = serde_json::json!(title);
    }
    if !meta.is_empty() {
        update["_meta"] = serde_json::Value::Object(meta.clone());
    }
    serde_json::json!({
        "sessionId": session_id,
        "update": update,
    })
}

#[cfg(test)]
mod environment_policy_default_tests {
    use super::*;
    use harn_vm::security::{EnvironmentPolicyKind, SessionEnvironment};
    use std::collections::BTreeMap;

    /// A synthetic name, deliberately not any variable this project or its
    /// operators actually use. A test that names a real credential variable
    /// publishes the thing it is meant to protect.
    const CANARY: &str = "HARN_PROBE_FAKE_API_KEY";
    const CANARY_VALUE: &str = "probe-must-not-cross";

    fn kind_for(params: serde_json::Value) -> EnvironmentPolicyKind {
        AcpServer::resolve_session_environment(
            &params,
            &harn_vm::security::LauncherEnvironment::capture(),
            None,
        )
        .expect("the policy must resolve")
        .kind()
    }

    /// Omission resolves to nothing at all.
    ///
    /// This assertion replaces one that pinned the filtered default, and the
    /// reason it changed is the point. Saying nothing first meant the
    /// operator's whole shell, credentials included, in every child running a
    /// model-authored tool call; then it meant the allowlist. Both were
    /// defensible and the movement between them is what broke a release
    /// (harn#8566), because no client could see it happen. A kind that
    /// omission resolves to is a kind this side can change under a client
    /// that never wrote one down, so omission resolves to a refusal.
    #[test]
    fn omitting_the_policy_resolves_to_no_kind_at_all() {
        let (message, data) = AcpServer::resolve_session_environment(
            &serde_json::json!({"cwd": "/tmp"}),
            &harn_vm::security::LauncherEnvironment::capture(),
            None,
        )
        .expect_err("an omitted policy must not resolve to any kind");
        assert_eq!(
            data["code"],
            serde_json::json!("environment_policy.missing")
        );
        assert_eq!(data["field"], serde_json::json!("environmentPolicy"));
        for kind in [
            EnvironmentPolicyKind::Inherited,
            EnvironmentPolicyKind::Isolated,
            EnvironmentPolicyKind::Granted,
        ] {
            assert!(
                message.contains(kind.as_str()),
                "the refusal must name {}: {message}",
                kind.as_str()
            );
        }
    }

    /// Inheriting the operator's environment stays possible. It just has to
    /// be asked for, which is the whole change.
    #[test]
    fn inheriting_remains_available_as_an_explicit_choice() {
        assert_eq!(
            kind_for(serde_json::json!({"environmentPolicy": {"kind": "inherited"}})),
            EnvironmentPolicyKind::Inherited,
        );
    }

    /// The consequence the default now buys, proven on the same map that
    /// becomes the child environment. Built from an explicit snapshot rather
    /// than the process environment so the assertion cannot depend on what
    /// else happens to be exported while the suite runs.
    #[test]
    fn the_default_policy_keeps_a_credential_shaped_name_out_of_a_child() {
        let mut snapshot = BTreeMap::new();
        snapshot.insert("PATH".to_string(), "/usr/bin".to_string());
        snapshot.insert(CANARY.to_string(), CANARY_VALUE.to_string());

        let environment = SessionEnvironment::launch_from_snapshot(
            EnvironmentPolicyKind::Isolated,
            Vec::new(),
            snapshot.clone(),
            &|name| snapshot.get(name).cloned(),
        )
        .expect("an isolated policy with no grants must launch");

        let child_env = harn_vm::security::resolve_env_for_command(
            &environment,
            "bash",
            &|name| snapshot.get(name).cloned(),
            &|_, _| None,
        )
        .expect("the child environment must resolve");

        assert!(
            !child_env.contains_key(CANARY),
            "the credential-shaped variable reached the child environment",
        );
        assert!(
            child_env.contains_key("PATH"),
            "the allowlist must still admit the variables a tool call needs",
        );
    }

    /// The negative control. Under the old default the same snapshot carries
    /// the canary straight through, so the assertion above is measuring the
    /// policy rather than an empty map.
    #[test]
    fn the_inherited_policy_does_carry_it_through() {
        let mut snapshot = BTreeMap::new();
        snapshot.insert("PATH".to_string(), "/usr/bin".to_string());
        snapshot.insert(CANARY.to_string(), CANARY_VALUE.to_string());

        let environment = SessionEnvironment::launch_from_snapshot(
            EnvironmentPolicyKind::Inherited,
            Vec::new(),
            snapshot.clone(),
            &|name| snapshot.get(name).cloned(),
        )
        .expect("the inherited policy must launch");

        let child_env = harn_vm::security::resolve_env_for_command(
            &environment,
            "bash",
            &|name| snapshot.get(name).cloned(),
            &|_, _| None,
        )
        .expect("the child environment must resolve");

        assert!(
            child_env.contains_key(CANARY),
            "the probe is wrong: inherited must carry the variable through",
        );
    }
}
