use super::delivery::TurnReply;
use super::*;

impl AcpServer {
    pub(super) fn prompt_admission(
        &mut self,
        session_id: &str,
    ) -> Result<Option<harn_vm::llm::ConservativeLlmBudget>, String> {
        let default_ceiling = self
            .default_budget
            .as_ref()
            .map(BudgetSpec::conservative_ceiling)
            .transpose()?
            .flatten();
        let Some(session) = self.sessions.get_mut(session_id) else {
            return Ok(None);
        };
        let requested_ceiling = match &session.budget {
            SessionBudget::Custom(spec) => spec.conservative_ceiling()?,
            _ => None,
        };
        let ceiling = match (default_ceiling, requested_ceiling) {
            (Some(default), Some(requested)) => Some(default.min(requested)),
            (default, requested) => default.or(requested),
        };
        if let Some(ceiling) = ceiling {
            if session.admission_unavailable {
                return Err("conservative admission must be configured before the first prompt; cold-restored sessions need a new independently allocated run".to_string());
            }
            match &session.admission {
                Some(budget) => budget.tighten(ceiling).map_err(|error| error.to_string())?,
                None => {
                    session.admission = Some(
                        harn_vm::llm::ConservativeLlmBudget::new(ceiling)
                            .map_err(|error| error.to_string())?,
                    );
                }
            }
        }
        if session.admission.is_none() {
            session.admission_unavailable = true;
        }
        Ok(session.admission.clone())
    }

    /// What `session_id` has spent on LLM calls across its whole life. A
    /// session's ceiling covers every turn, in this process and in any earlier
    /// one that ran it, so the first read in a process comes from the canonical
    /// store and later turns carry the total forward in memory.
    pub(super) async fn session_llm_spend_usd(&self, session_id: &str) -> Result<f64, String> {
        let Some(session) = self.sessions.get(session_id) else {
            return Ok(0.0);
        };
        let llm_spend = session.concurrent_control.llm_spend.clone();
        let store_scope = session.store_scope.clone();
        let known = llm_spend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .spent_usd;
        if let Some(spent) = known {
            return Ok(spent);
        }
        let spent = store_scope
            .run(harn_vm::agent_session_spend::load_session_llm_spend_usd(
                store_scope.workspace(),
                session_id,
            ))
            .await
            .map_err(|error| error.to_string())?;
        llm_spend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .spent_usd = Some(spent);
        Ok(spent)
    }

    pub(super) async fn handle_session_prompt(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
        cancellation: Option<Arc<PromptCancellation>>,
        reply: TurnReply,
    ) {
        let checkpoint_tracking = params
            .get("sessionId")
            .and_then(serde_json::Value::as_str)
            .and_then(|session_id| self.sessions.get(session_id))
            .is_some_and(|session| session.workspace_checkpoint);
        if checkpoint_tracking
            && !matches!(
                params.get("messageId").and_then(serde_json::Value::as_str),
                Some(message_id) if !message_id.trim().is_empty()
            )
        {
            self.send_prompt_protocol_error(
                id,
                "workspaceCheckpoint tracking requires a nonempty messageId",
            );
            return;
        }
        let admission = match params.get("sessionId").and_then(|value| value.as_str()) {
            Some(session_id) => match self.prompt_admission(session_id) {
                Ok(admission) => admission,
                Err(error) => {
                    self.send_prompt_error(id, &error);
                    return;
                }
            },
            None => None,
        };
        let quota = self.machine_spend_quota.clone();
        let inner = Box::pin(async {
            let prompt =
                Box::pin(self.handle_session_prompt_scoped(id, params, cancellation, &reply));
            match quota {
                Some(quota) => quota.scope(prompt).await.map_err(|error| error.to_string()),
                None => {
                    prompt.await;
                    Ok(())
                }
            }
        });
        let scope_error = match admission {
            Some(budget) => budget
                .scope(inner)
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result)
                .err(),
            None => inner.await.err(),
        };
        if let Some(session_id) = params.get("sessionId").and_then(|value| value.as_str()) {
            if let Err(error) = harn_vm::agent_sessions::settle_saved_prompt(session_id) {
                harn_vm::events::log_warn("session.prompt", &error);
            }
        }
        if let Some(error) = scope_error {
            let session_id = session_id_param(params).unwrap_or_default();
            self.turn_failed(
                id,
                &session_id,
                &reply,
                &error,
                harn_vm::llm::AgentTerminalClass::GenericThrow,
                super::types::AcpPromptFailureFacts::default(),
            );
        }
    }

    async fn handle_session_prompt_scoped(
        &mut self,
        id: &serde_json::Value,
        params: &serde_json::Value,
        prepared_cancellation: Option<Arc<PromptCancellation>>,
        reply: &TurnReply,
    ) {
        let session_id = match params.get("sessionId").and_then(|v| v.as_str()) {
            Some(s) => s.to_string(),
            None => {
                self.send_prompt_protocol_error(id, "Missing sessionId");
                return;
            }
        };

        let prompt = match normalize_acp_prompt(params) {
            Ok(prompt) => prompt,
            Err(message) => {
                self.send_prompt_protocol_error(id, &message);
                return;
            }
        };
        let prompt_text = prompt.text.clone();
        let save_on_arrival = match save_on_arrival(params, &prompt) {
            Ok(save) => save,
            Err(message) => {
                self.send_prompt_protocol_error(id, &message);
                return;
            }
        };
        if let Some(boundary_id) = prompt.correlation.message_id.as_deref() {
            if let Some(session) = self.sessions.get(&session_id) {
                if session.workspace_checkpoint {
                    match session.checkpoint_tracking.contains(boundary_id) {
                        Ok(false) => {}
                        Ok(true) => {
                            self.send_prompt_protocol_error(
                                id,
                                "messageId was already used by this checkpoint lineage",
                            );
                            return;
                        }
                        Err(error) => {
                            self.send_prompt_protocol_error(id, error);
                            return;
                        }
                    }
                }
            }
        }

        let candidate_task = if self.concurrent_controls.task_admission.is_some() {
            match TaskPromptTarget::from_params(params) {
                Ok(Some(target)) => {
                    if !self.sessions.contains_key(&session_id) {
                        self.send_prompt_protocol_error(
                            id,
                            &format!("Unknown session: {session_id}"),
                        );
                        return;
                    }
                    Some(target)
                }
                Ok(None) => None,
                Err(error) => {
                    self.send_error(id, error.rpc_code(), error.message());
                    return;
                }
            }
        } else {
            None
        };

        let (
            cancellation,
            current_mode_id,
            inject_state,
            tool_call_cancellations,
            session_budget,
            llm_spend,
        ) = match self.sessions.get_mut(&session_id) {
            Some(s) => {
                s.host_bridge = None;
                (
                    prepared_cancellation.unwrap_or_else(|| s.cancellation.prepare_prompt()),
                    s.current_mode_id.clone(),
                    s.inject_state.clone(),
                    s.concurrent_control.tool_call_cancellations.clone(),
                    s.budget.clone(),
                    s.concurrent_control.llm_spend.clone(),
                )
            }
            None => {
                self.send_prompt_protocol_error(id, &format!("Unknown session: {session_id}"));
                return;
            }
        };
        let prompt_budget = match session_budget {
            SessionBudget::Inherit => self.default_budget.clone(),
            SessionBudget::Unlimited => None,
            SessionBudget::Custom(spec) => Some(spec),
        };
        if let Err(error) = harn_vm::agent_sessions::open_or_create_with_actor_chain(
            Some(session_id.clone()),
            self.actor_chain(),
        ) {
            self.send_session_open_error(id, &error);
            return;
        }
        let _session_guard = harn_vm::agent_sessions::enter_current_session(session_id.clone());
        if let Err(message) = self.sync_session_root_from_workspace_anchor(&session_id) {
            self.send_prompt_error(id, &message);
            return;
        }
        let (cwd, project_root, store_scope, environment_policy, workspace_checkpoint) =
            match self.sessions.get(&session_id) {
                Some(session) => (
                    session.cwd.clone(),
                    session.project_root.clone(),
                    session.store_scope.clone(),
                    session.environment_policy.clone(),
                    session.workspace_checkpoint,
                ),
                None => {
                    self.send_prompt_protocol_error(id, &format!("Unknown session: {session_id}"));
                    return;
                }
            };
        if let Some((message_id, content)) = save_on_arrival {
            let saved = store_scope
                .run(harn_vm::save_prompt_on_arrival(
                    &session_id,
                    &message_id,
                    &content,
                ))
                .await;
            // The agent loop still saves a prompt this step could not.
            let left = match saved {
                Ok(harn_vm::PromptSave::Saved | harn_vm::PromptSave::AlreadySaved) => None,
                Ok(harn_vm::PromptSave::Left(reason)) => Some(reason.to_string()),
                Err(error) => Some(error.to_string()),
            };
            if let Some(reason) = left {
                harn_vm::events::log_warn(
                    "session.prompt",
                    &format!("prompt `{message_id}` was not saved on arrival: {reason}"),
                );
            }
        }
        let host_responder = if let Some(binder) = self.host_responder.clone() {
            let bind_root = project_root.clone();
            let binding =
                async move { tokio::task::spawn_blocking(move || binder.bind(&bind_root)).await };
            let bound = tokio::select! {
                biased;
                () = cancellation.wait_cancelled() => {
                    self.turn_ended(id, &session_id, reply, cancelled_prompt_result(&cancellation, None));
                    return;
                }
                result = binding => result.unwrap_or_else(|_| {
                    Err("Embedder host responder binder failed".to_string())
                }),
            };
            match bound {
                Ok(responder) => Some(responder),
                Err(message) => {
                    self.send_prompt_error(id, &format!("Host responder unavailable: {message}"));
                    return;
                }
            }
        } else {
            None
        };
        let turn_budget = llm_spend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .turn_budget(prompt_budget);
        // A capped turn whose earlier spend is unknown cannot be held to the
        // session's ceiling, so it fails closed. An uncapped turn still runs,
        // but its total is neither carried nor persisted: it would omit the
        // unread earlier spend and overwrite the stored total with less.
        let llm_spent_usd = match self.session_llm_spend_usd(&session_id).await {
            Ok(spent) => Some(spent),
            Err(message) if turn_budget.llm_cost_usd.is_some() => {
                self.send_prompt_error(id, &message);
                return;
            }
            Err(_) => None,
        };
        #[cfg(feature = "hostlib")]
        harn_hostlib::fs::configure_session_root(&session_id, &project_root);
        let before_turn_transcript = harn_vm::agent_sessions::transcript(&session_id)
            .unwrap_or_else(|| {
                harn_vm::agent_sessions::snapshot(&session_id).unwrap_or(harn_vm::VmValue::Nil)
            });
        #[cfg(feature = "hostlib")]
        let before_turn_fs_snapshots: HashSet<String> =
            harn_hostlib::fs_snapshot::list_snapshots(&session_id)
                .map(|snapshots| {
                    snapshots
                        .into_iter()
                        .map(|snapshot| snapshot.snapshot_id)
                        .collect()
                })
                .unwrap_or_default();

        let (source, source_path) = if let Some(ref pipeline_path) = self.pipeline {
            let full_path = if Path::new(pipeline_path).is_absolute() {
                PathBuf::from(pipeline_path)
            } else {
                cwd.join(pipeline_path)
            };
            match std::fs::read_to_string(&full_path) {
                Ok(src) => (src, Some(full_path)),
                Err(e) => {
                    let message = format!("Failed to read pipeline {}: {e}", full_path.display());
                    self.send_prompt_error(id, &message);
                    return;
                }
            }
        } else {
            // Inline-prompt mode has no persistent pipeline source to host
            // `@command`-tagged decls, so a leading slash invocation can
            // only be the user expecting to invoke an advertised command
            // that doesn't exist. Surface a friendly error instead of
            // wrapping `/foo args` into
            // `pipeline main(harness: Harness) { /foo args }`,
            // which would fail with a generic "Compilation error" later.
            if parse_slash_invocation(&prompt_text).is_some() {
                self.send_prompt_error(
                    id,
                    "Slash commands require `--pipeline <file>`; the agent is running in inline mode.",
                );
                return;
            }
            // Wrap inline prompt source in a pipeline so the compiler has
            // an entry point.
            let wrapped = format!("pipeline main(harness: Harness) {{\n{prompt_text}\n}}");
            (wrapped, None)
        };

        // Hot-reload: re-discover slash-commands from the just-loaded
        // source and emit `available_commands_update` if the set changed
        // since the last advertise. Only meaningful when a pipeline file
        // is configured; inline prompts have no persistent surface to
        // attach commands to.
        if source_path.is_some() {
            self.refresh_advertised_commands(&session_id, &source);
        }

        // Slash-command dispatch: if the prompt begins with `/<name>` and
        // `<name>` matches an advertised command, route to the named
        // pipeline with the post-name text as the new `prompt`. Unknown
        // slashes fall through unmodified — the default pipeline can
        // choose to treat them as text or surface its own diagnostic.
        let (effective_prompt, target_pipeline) = match parse_slash_invocation(&prompt_text) {
            Some((cmd_name, args)) => {
                let pipeline_name = self.sessions.get(&session_id).and_then(|session| {
                    session
                        .advertised_commands
                        .iter()
                        .find(|c| c.name == cmd_name)
                        .map(|c| c.pipeline_name.clone())
                });
                match pipeline_name {
                    Some(name) => (args.to_string(), Some(name)),
                    None => (prompt_text.clone(), None),
                }
            }
            None => (prompt_text.clone(), None),
        };
        let prompt_text = effective_prompt;
        let mut prompt = prompt;
        if prompt_text != prompt.text {
            retarget_prompt_text(&mut prompt, prompt_text.clone());
        }

        // Preparing the VM below stages a lazy default event log on this
        // thread. Resolve the turn's durable sink first so that preparation
        // cannot move its events from `HARN_EVENT_LOG_DIR`'s session file into
        // an event-log topic; it is registered once admission succeeds.
        let durable_sink = harn_vm::agent_sessions::DurableEventSink::resolve(&session_id);
        let compile_started = Instant::now();
        let (chunk, cache_hit) = match self.compile_pipeline_cached(
            &source,
            source_path.as_deref(),
            target_pipeline.as_deref(),
        ) {
            Ok(value) => value,
            Err(message) => {
                // Drop the error's "Compilation error: " prefix added inside
                // the helper — the caller used to format it identically.
                let mut formatted = message
                    .strip_prefix("Compilation error: ")
                    .map(|rest| format!("Compilation error: {rest}"))
                    .unwrap_or(message);
                if let Err(error) = self.clear_active_prompt_transport(&session_id).await {
                    formatted.push_str(&format!("; failed to persist agent events: {error}"));
                }
                self.send_prompt_error(id, &formatted);
                return;
            }
        };
        let compile_ms = compile_started.elapsed().as_millis() as u64;
        if let Some(reason) = self.child_egress.startup_failure() {
            let mut message = format!("Commands have no network path: {reason}");
            if let Err(error) = self.clear_active_prompt_transport(&session_id).await {
                message.push_str(&format!("; failed to persist agent events: {error}"));
            }
            self.send_prompt_error(id, &message);
            return;
        }
        let mode_policy = modes::ModePolicyScope::new(&current_mode_id, &self.sandbox)
            .with_child_egress(&self.child_egress);
        // Both scoped spans are boxed before they are awaited. `Scoped` holds the
        // wrapped future inline, so keeping these on the stack would add the whole
        // prompt body's state to this frame, which a nested descent re-enters.
        let (vm_baseline, vm_baseline_cache_hit, vm_baseline_prepare_ms) = match store_scope
            .run(mode_policy.run(Box::pin(self.prepare_vm_baseline_cached(
                &source,
                source_path.as_deref(),
                target_pipeline.as_deref(),
                &cwd,
                &project_root,
                &store_scope,
                &current_mode_id,
            ))))
            .await
        {
            Ok(value) => value,
            Err(mut message) => {
                if let Err(error) = self.clear_active_prompt_transport(&session_id).await {
                    message.push_str(&format!("; failed to persist agent events: {error}"));
                }
                self.send_prompt_error(id, &message);
                return;
            }
        };
        // Compile and host preparation precede task execution. Durable admission
        // and its current owner become visible together before bytecode executes.
        let control = self
            .sessions
            .get(&session_id)
            .expect("prepared session")
            .concurrent_control
            .clone();
        if !self.claim_turn_admission(id, &session_id, reply) {
            return;
        }
        let owner = match control.admit_and_bind_prompt(
            candidate_task.clone(),
            cancellation.clone(),
            || match (&self.concurrent_controls.task_admission, &candidate_task) {
                (Some(admission), Some(target)) => admission.admit_prompt(&session_id, target),
                _ => Ok(()),
            },
        ) {
            Ok(owner) => owner,
            Err(error) => {
                self.send_error(id, error.rpc_code(), error.message());
                return;
            }
        };
        let mut checkpoint_reserved = false;
        if workspace_checkpoint {
            if let Some(boundary_id) = prompt.correlation.message_id.as_deref() {
                let tracking = &self
                    .sessions
                    .get(&session_id)
                    .expect("admitted session")
                    .checkpoint_tracking;
                match tracking.reserve(boundary_id) {
                    Ok(true) => checkpoint_reserved = true,
                    Ok(false) => tracking.fail(
                        boundary_id,
                        "messageId was already used by this checkpoint lineage".to_string(),
                    ),
                    Err(_) => {}
                }
            }
        }
        #[cfg(feature = "hostlib")]
        if checkpoint_reserved {
            if let Some(boundary_id) = prompt.correlation.message_id.as_deref() {
                // A failed capture must not prevent the person's prompt running.
                // The scan runs off this thread so other requests keep moving;
                // only this turn waits for it.
                let tracking = self
                    .sessions
                    .get(&session_id)
                    .expect("admitted session")
                    .checkpoint_tracking
                    .clone();
                let (owner_id, boundary, root, scope) = (
                    session_id.clone(),
                    boundary_id.to_string(),
                    cwd.clone(),
                    store_scope.clone(),
                );
                let capture = harn_vm::orchestration::run_blocking_with_ambient({
                    let tracking = tracking.clone();
                    move || tracking.capture_boundary(&owner_id, &boundary, &root, &scope, true)
                })
                .await;
                if let Err(error) = capture {
                    tracking.fail(
                        boundary_id,
                        format!("checkpoint capture did not finish: {error}"),
                    );
                }
            }
        }
        #[cfg(not(feature = "hostlib"))]
        let _ = (workspace_checkpoint, checkpoint_reserved);
        self.turn_started(&session_id, reply);
        let output = self
            .output
            .for_prompt(prompt.correlation.clone(), owner.task().cloned());
        let output = super::module_progress::ModuleProgressGate::default().observe(output);
        // Durable subscribers stay session-owned; this transport stays with its turn.
        clear_session_sinks(&session_id);
        if let Some(sink) = durable_sink {
            sink.register(&session_id);
        }
        let event_transport = harn_vm::agent_events::AgentEventTransport::new(Arc::new(
            AcpAgentEventSink::for_prompt(
                output.clone(),
                owner,
                super::delivery::PromptReceipts::new(
                    self.concurrent_controls.pending_prompts.clone(),
                    self.output.clone(),
                ),
                super::usage::PromptUsage::new(&session_id),
            )
            .with_elicitations(self.elicitations.clone()),
        ));
        let bridge = Arc::new(AcpBridge {
            client_capabilities: self
                .client_capabilities
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            session_id: session_id.clone(),
            output: output.clone(),
            outbound: self.outbound.clone(),
            elicitations: self.elicitations.clone(),
            cancellation: cancellation.clone(),
            assistant_state: std::sync::Mutex::new(VisibleTextState::default()),
            host_responder,
        });
        let host_bridge = Arc::new(harn_vm::bridge::HostBridge::from_outbound_requests(
            self.outbound.clone(),
            Arc::new(move |line| {
                output.write_line(line);
                Ok(())
            }),
            harn_vm::bridge::HostBridgeControlState::new(
                cancellation.cancelled.clone(),
                cancellation.notify.clone(),
                inject_state,
                tool_call_cancellations,
            ),
        ));
        host_bridge.set_session_id(&bridge.session_id);
        host_bridge.set_caller_message_id(prompt.correlation.message_id.clone());
        #[cfg(feature = "hostlib")]
        if workspace_checkpoint {
            let tracking = self
                .sessions
                .get(&session_id)
                .expect("admitted session")
                .checkpoint_tracking
                .clone();
            let owner_id = session_id.clone();
            let checkpoint_root = cwd.clone();
            let checkpoint_scope = store_scope.clone();
            host_bridge.set_user_injection_boundary(Arc::new(
                move |injected_session, message_id, stage| {
                    if injected_session == owner_id {
                        match stage {
                            harn_vm::bridge::UserInjectionStage::Before => tracking
                                .capture_boundary(
                                    injected_session,
                                    message_id,
                                    &checkpoint_root,
                                    &checkpoint_scope,
                                    false,
                                ),
                            harn_vm::bridge::UserInjectionStage::Delivered => {
                                tracking.finish_injection(message_id, true);
                            }
                            harn_vm::bridge::UserInjectionStage::Failed => {
                                tracking.finish_injection(message_id, false);
                            }
                            _ => tracking.finish_injection(message_id, false),
                        }
                    }
                },
            ));
            let owner_id = session_id.clone();
            let call_scope = store_scope.clone();
            host_bridge.set_tool_execution_boundary(Arc::new(
                move |tool_call_id, side_effect, stage| {
                    super::checkpoint_tracking::attribute_tool_execution(
                        &owner_id,
                        &call_scope,
                        tool_call_id,
                        side_effect,
                        stage,
                    )
                },
            ));
        }
        if let Some(session) = self.sessions.get_mut(&session_id) {
            session.host_bridge = Some(host_bridge.clone());
            session
                .concurrent_control
                .set_prompt_transport(event_transport.clone());
        }
        if cancellation.cancelled.load(Ordering::SeqCst) {
            let error = self.clear_active_prompt_transport(&session_id).await.err();
            self.turn_ended(
                id,
                &session_id,
                reply,
                cancelled_prompt_result(&cancellation, error.as_ref()),
            );
            return;
        }
        bridge.send_log("info", &format!("ACP_BOOT: compile_ms={compile_ms} cache={}", if cache_hit { "hit" } else { "miss" }), Some(serde_json::json!({
            "compile_ms":compile_ms,"compile_cache":if cache_hit {"hit"} else {"miss"},
            "pipeline":source_path.as_ref().map(|path|path.display().to_string()).unwrap_or_else(||"<inline>".into()),
        })));
        let profile_turn = self.begin_profile_turn(&session_id);
        let builtin_profile = (profile_turn != 0).then(harn_vm::builtin_profile::enable);
        let host_bridge_for_response = host_bridge.clone();
        let runtime_configurator = self.runtime_configurator.clone();
        let flight_recorder = runtime_configurator
            .flight_recorder(&session_id)
            .unwrap_or_else(|| self.flight_recorder.clone());
        let execution = runtime_configurator.run_prompt(
            AcpPromptExecutionContext {
                session_id: &session_id,
                cwd: &cwd,
                project_root: &project_root,
                capability_policy: mode_policy.policy(),
                budget: &turn_budget,
                host_bridge: &host_bridge_for_response,
                cancelled: &cancellation.cancelled,
            },
            Box::pin(store_scope.run(mode_policy.run(Box::pin(async {
                // A person asking again is the signal to try a route that was failing.
                let _prompt_guard = harn_vm::llm::begin_interactive_prompt(&session_id);
                let _budget_guard = turn_budget.install_session_turn(llm_spent_usd.unwrap_or(0.0));
                let _spend_recorder = SessionSpendRecorder::new(
                    llm_spend.clone(),
                    &_budget_guard,
                    llm_spent_usd.is_some(),
                );
                execute::execute_chunk(
                    chunk,
                    bridge.clone(),
                    host_bridge,
                    execute::PromptGlobals {
                        text: &prompt_text,
                        content: &prompt.content,
                        messages: &prompt.messages,
                    },
                    execute::VmSetup {
                        flight_recorder,
                        prompt_id: prompt.correlation.message_id.as_deref(),
                        source: &source,
                        baseline: vm_baseline.as_ref(),
                        baseline_cache_hit: vm_baseline_cache_hit,
                        baseline_prepare_ms: vm_baseline_prepare_ms,
                        source_path: source_path.as_deref(),
                        cwd: &cwd,
                        project_root: Some(&project_root),
                        runtime_configurator: self.runtime_configurator.clone(),
                        session_environment: environment_policy.clone(),
                    },
                )
                .await
            })))),
        );
        let result = event_transport.scope(execution).await;
        self.finish_profile_turn(&session_id, profile_turn);
        drop(builtin_profile);
        let sink_flush_error = self.clear_active_prompt_transport(&session_id).await.err();
        let turn_spent_usd = llm_spent_usd.and_then(|_| {
            llm_spend
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .spent_usd
        });
        let persisted = match turn_spent_usd {
            Some(spent) => {
                store_scope
                    .run(harn_vm::agent_session_spend::record_session_llm_spend_usd(
                        store_scope.workspace(),
                        &session_id,
                        spent,
                    ))
                    .await
            }
            None => Ok(()),
        };
        if let Err(error) = persisted {
            bridge.send_log(
                "warn",
                &format!("Session spend was not persisted; a resumed session may under-count it: {error}"),
                None,
            );
        }

        match result {
            Ok(output) => {
                if cancellation.cancelled.load(Ordering::SeqCst) {
                    self.turn_ended(
                        id,
                        &session_id,
                        reply,
                        cancelled_prompt_result(&cancellation, sink_flush_error.as_ref()),
                    );
                    return;
                }
                if let Some(error) = sink_flush_error {
                    self.turn_failed(
                        id,
                        &session_id,
                        reply,
                        &format!(
                            "Failed to persist agent events before prompt completion: {error}"
                        ),
                        harn_vm::llm::AgentTerminalClass::GenericThrow,
                        super::types::AcpPromptFailureFacts::default(),
                    );
                    return;
                }
                if !output.is_empty() {
                    bridge.send_update(&output);
                }
                let (stop_reason, meta) = host_bridge_for_response
                    .take_prompt_terminal_receipt()
                    .map_or_else(
                        || ("end_turn".to_string(), None),
                        |receipt| {
                            let meta = AcpMeta::terminal(receipt.terminal)
                                .with_goal_outcome(receipt.goal_outcome);
                            (receipt.stop_reason, Some(meta))
                        },
                    );
                if stop_reason != "cancelled" {
                    #[cfg(feature = "hostlib")]
                    let fs_snapshot_ids = harn_hostlib::fs_snapshot::list_snapshots(&session_id)
                        .map(|snapshots| {
                            snapshots
                                .into_iter()
                                .filter_map(|snapshot| {
                                    (!before_turn_fs_snapshots.contains(&snapshot.snapshot_id))
                                        .then_some(snapshot.snapshot_id)
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    #[cfg(not(feature = "hostlib"))]
                    let fs_snapshot_ids = Vec::new();
                    let _ = harn_vm::agent_sessions::record_completed_turn_checkpoint(
                        &session_id,
                        before_turn_transcript,
                        fs_snapshot_ids,
                    );
                }
                self.turn_ended(
                    id,
                    &session_id,
                    reply,
                    serde_json::to_value(AcpSessionPromptResult { stop_reason, meta })
                        .expect("ACP prompt result serializes"),
                );
            }
            Err(e) => {
                if cancellation.cancelled.load(Ordering::SeqCst) {
                    self.turn_ended(
                        id,
                        &session_id,
                        reply,
                        cancelled_prompt_result(&cancellation, sink_flush_error.as_ref()),
                    );
                    return;
                }
                let terminal_class = e.terminal_class;
                let facts = e.facts;
                let message = match sink_flush_error {
                    Some(error) => {
                        format!("{}; failed to persist agent events: {error}", e.message)
                    }
                    None => e.message,
                };
                self.turn_failed(id, &session_id, reply, &message, terminal_class, facts);
            }
        }
    }
}

/// The message id and content to save before the turn, when the prompt asks for
/// it. Plain text is saved as text, the way an agent loop adds it.
fn save_on_arrival(
    params: &serde_json::Value,
    prompt: &schema::NormalizedAcpPrompt,
) -> Result<Option<(String, serde_json::Value)>, String> {
    match params.get("saveOnArrival") {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => return Ok(None),
        Some(serde_json::Value::Bool(true)) => {}
        Some(_) => return Err("session/prompt: saveOnArrival must be a boolean".to_string()),
    }
    let message_id = prompt
        .correlation
        .message_id
        .clone()
        .ok_or("session/prompt: saveOnArrival requires a messageId")?;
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

/// The prompt result for a turn the user stopped (harn#7581).
///
/// A cancel is a terminal outcome like any other, so it carries
/// `_meta.harn.terminal` the way every non-cancelled path does. It used to
/// report only `stopReason: "cancelled"`, which left readers of the typed
/// terminal — the headless result, the eval meter, the session inspector —
/// seeing a turn with no terminal at all and reporting it as still open. The
/// loop does not seal `cancelled` itself: the adapter observes the cancel one
/// layer up, which is why the outcome is constructed here.
pub(super) fn cancelled_prompt_result(
    cancellation: &PromptCancellation,
    persistence_error: Option<&harn_vm::agent_events::AgentEventSinkError>,
) -> serde_json::Value {
    let terminal = harn_vm::agent_events::AgentTerminalOutcome::new(
        harn_vm::agent_events::AgentTerminalKind::UserCancelled,
        cancellation
            .method
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_str(),
    );
    let mut result = serde_json::json!({
        "stopReason": "cancelled",
        "_meta": {"harn": {"terminal": terminal}},
    });
    if let Some(error) = persistence_error {
        result["_meta"]["harn"]["persistenceError"] = serde_json::Value::String(error.to_string());
    }
    result
}
