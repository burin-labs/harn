use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::state::Debugger;
use crate::protocol::*;

impl Debugger {
    pub(crate) fn handle_set_breakpoints(&mut self, msg: &DapMessage) -> Vec<DapResponse> {
        // Per DAP spec, each setBreakpoints request is the *complete* set
        // of breakpoints for one source file. We must therefore drop any
        // existing breakpoints for that file before re-adding, but
        // *preserve* breakpoints from other files (multi-file pipelines).
        let request_path = msg
            .arguments
            .as_ref()
            .and_then(|a| a.get("source"))
            .and_then(|s| s.get("path"))
            .and_then(|p| p.as_str())
            .map(|s| s.to_string());

        if let Some(ref path) = request_path {
            self.breakpoints
                .retain(|bp| bp.source.as_ref().and_then(|s| s.path.as_ref()) != Some(path));
        } else {
            // Source-less request -- legacy behavior, clear everything.
            self.breakpoints.clear();
        }

        let runnable = self.runnable_lines(request_path.as_deref());
        if let Some(args) = &msg.arguments {
            if let Some(bps) = args.get("breakpoints").and_then(|b| b.as_array()) {
                for bp in bps {
                    if let Some(line) = bp.get("line").and_then(|l| l.as_i64()) {
                        let id = self.next_bp_id;
                        self.next_bp_id += 1;
                        let condition = bp
                            .get("condition")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty());
                        let hit_condition = bp
                            .get("hitCondition")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty());
                        let log_message = bp
                            .get("logMessage")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty());
                        let triggered_by = bp
                            .get("triggeredBy")
                            .and_then(|t| t.as_array())
                            .map(|arr| arr.iter().filter_map(|v| v.as_i64()).collect::<Vec<_>>())
                            .filter(|v: &Vec<i64>| !v.is_empty());
                        let message = match &runnable {
                            Ok(lines) => (!u32::try_from(line)
                                .is_ok_and(|line| lines.contains(&line)))
                            .then(|| "No code runs on this line.".to_string()),
                            Err(reason) => Some(reason.clone()),
                        };
                        self.breakpoints.push(Breakpoint {
                            id,
                            verified: message.is_none(),
                            message,
                            line,
                            source: request_path.clone().map(|p| Source {
                                name: None,
                                path: Some(p),
                                source_reference: None,
                            }),
                            condition,
                            hit_condition,
                            log_message,
                            triggered_by,
                        });
                    }
                }
            }
        }
        self.drop_stale_breakpoint_state();

        if let Some(vm) = &mut self.vm {
            // Push per-file breakpoint sets so the VM can match
            // (file, line) precisely instead of treating the lines as
            // global wildcards.
            let mut by_file: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for bp in &self.breakpoints {
                let key = bp
                    .source
                    .as_ref()
                    .and_then(|s| s.path.clone())
                    .unwrap_or_default();
                by_file.entry(key).or_default().push(bp.line as usize);
            }
            // If this request cleared the source's final breakpoint,
            // mirror the empty set to the VM. `by_file` only contains
            // files that still have active breakpoints.
            if let Some(path) = request_path.as_deref() {
                if !by_file.contains_key(path) {
                    vm.set_breakpoints_for_file(path, Vec::new());
                }
            }
            let known_keys: Vec<String> = by_file.keys().cloned().collect();
            for key in known_keys.iter() {
                vm.set_breakpoints_for_file(key, by_file[key].clone());
            }
        }

        let seq = self.next_seq();
        vec![DapResponse::success(
            seq,
            msg.seq,
            "setBreakpoints",
            // DAP answers one entry per requested breakpoint, in order, so
            // only this source's set — never other files' breakpoints.
            Some(json!({ "breakpoints": self.breakpoints.iter().filter(|bp| {
                bp.source.as_ref().and_then(|s| s.path.as_ref()) == request_path.as_ref()
            }).collect::<Vec<_>>() })),
        )]
    }

    /// Replace the full function-breakpoint list. The DAP spec sends
    /// the complete set on every edit, so we drop the existing list
    /// wholesale, allocate fresh ids, mirror onto the VM, and answer
    /// verified=true for each function the program has.
    pub(crate) fn handle_set_function_breakpoints(&mut self, msg: &DapMessage) -> Vec<DapResponse> {
        self.function_breakpoints.clear();
        if let Some(args) = &msg.arguments {
            if let Some(bps) = args.get("breakpoints").and_then(|b| b.as_array()) {
                for bp in bps {
                    if let Some(name) = bp.get("name").and_then(|n| n.as_str()) {
                        let id = self.next_bp_id;
                        self.next_bp_id += 1;
                        let condition = bp
                            .get("condition")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty());
                        let hit_condition = bp
                            .get("hitCondition")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                            .filter(|s| !s.is_empty());
                        self.function_breakpoints.push(FunctionBreakpoint {
                            name: name.to_string(),
                            condition,
                            hit_condition,
                            id,
                        });
                    }
                }
            }
        }
        // Mirror onto the VM so Vm::push_closure_frame latches the hit
        // on entry to any matching function.
        let names = self.effective_function_breakpoint_names();
        if let Some(vm) = &mut self.vm {
            vm.set_function_breakpoints(names);
        }
        self.drop_stale_breakpoint_state();

        let seq = self.next_seq();
        let verified: Vec<_> = self
            .function_breakpoints
            .iter()
            .map(|fb| self.function_breakpoint_status(fb))
            .collect();
        vec![DapResponse::success(
            seq,
            msg.seq,
            "setFunctionBreakpoints",
            Some(json!({ "breakpoints": verified })),
        )]
    }

    /// The lines of a file a program can stop on. Without a path the request
    /// means the launched program.
    fn runnable_lines(&self, path: Option<&str>) -> Result<BTreeSet<u32>, String> {
        let source = match path {
            Some(path) => std::fs::read_to_string(path)
                .map_err(|error| format!("Cannot read {path}: {error}"))?,
            None => self
                .source_content
                .clone()
                .ok_or("No program is loaded yet.")?,
        };
        harn_vm::compile_source(&source)
            .map(|chunk| chunk.executable_lines())
            .map_err(|error| format!("The file does not compile: {error}"))
    }

    fn function_breakpoint_status(&self, breakpoint: &FunctionBreakpoint) -> serde_json::Value {
        let message = match &self.program_functions {
            None => "Checked when the program is loaded.",
            Some(names) if names.contains(&breakpoint.name) => {
                return json!({ "id": breakpoint.id, "verified": true, "line": 0 });
            }
            Some(_) => {
                "The program file has no such function. An imported file may, and then it stops there."
            }
        };
        json!({ "id": breakpoint.id, "verified": false, "message": message, "line": 0 })
    }

    /// Tell the client which function breakpoints a freshly loaded program has.
    pub(crate) fn report_function_breakpoints(&mut self) -> Vec<DapResponse> {
        let statuses: Vec<_> = self
            .function_breakpoints
            .iter()
            .map(|breakpoint| self.function_breakpoint_status(breakpoint))
            .collect();
        statuses
            .into_iter()
            .map(|breakpoint| {
                let seq = self.next_seq();
                DapResponse::event(
                    seq,
                    "breakpoint",
                    Some(json!({ "reason": "changed", "breakpoint": breakpoint })),
                )
            })
            .collect()
    }

    pub(crate) fn handle_set_exception_breakpoints(
        &mut self,
        msg: &DapMessage,
    ) -> Vec<DapResponse> {
        // Parse both the legacy `filters: [name]` list and the
        // newer per-filter condition form
        // `filterOptions: [{filterId, condition}]` (#111). The two
        // are union-merged into `exception_filters` — the map keys
        // decide whether a raised exception kind stops; the value
        // carries the optional condition expression.
        let args = msg.arguments.as_ref();
        let simple_filters = args
            .and_then(|a| a.get("filters"))
            .and_then(|f| f.as_array())
            .cloned()
            .unwrap_or_default();
        let filter_options = args
            .and_then(|a| a.get("filterOptions"))
            .and_then(|f| f.as_array())
            .cloned()
            .unwrap_or_default();

        let mut new_filters: BTreeMap<String, Option<String>> = BTreeMap::new();
        for filter in &simple_filters {
            if let Some(name) = filter.as_str() {
                new_filters.insert(name.to_string(), None);
            }
        }
        for opt in &filter_options {
            if let Some(name) = opt.get("filterId").and_then(|v| v.as_str()) {
                let cond = opt
                    .get("condition")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty());
                new_filters.insert(name.to_string(), cond);
            }
        }

        self.exception_filters = new_filters;
        // Legacy single-toggle behavior: "all" still acts as break-on-
        // anything-thrown for Harn exceptions that don't have a typed
        // kind. Any per-kind filter also keeps break_on_exceptions live
        // because the agent-loop throwers can surface through the same
        // Vm::Thrown path today — the filter gate in step_running_vm
        // then narrows to the selected kinds.
        self.break_on_exceptions = !self.exception_filters.is_empty();
        // Issue #1868: hoist the subagent-lifecycle filter flags off
        // the map so the WorkerSuspended/WorkerResumed emission path
        // doesn't have to re-scan it on every event.
        self.break_on_subagent_suspend = self.exception_filters.contains_key("break-on-suspend");
        self.break_on_subagent_resume = self.exception_filters.contains_key("break-on-resume");
        self.break_on_drain_decision = self
            .exception_filters
            .contains_key("break-on-drain-decision");

        let seq = self.next_seq();
        vec![DapResponse::success(
            seq,
            msg.seq,
            "setExceptionBreakpoints",
            None,
        )]
    }

    /// True if the filter for `kind` is enabled and (if it has a
    /// condition) the condition evaluates truthy. Called from the
    /// exception-path in step_running_vm to gate a stop on the
    /// user's selection.
    pub(crate) fn exception_filter_matches(&mut self, kind: &str) -> bool {
        let Some(cond) = self.exception_filters.get(kind).cloned() else {
            return false;
        };
        match cond {
            None => true,
            Some(expr) => {
                self.ensure_runtime();
                if let Some(vm) = self.vm.as_mut() {
                    let runtime = self.runtime.as_ref().unwrap();
                    let local_set = self.local_set.as_ref().unwrap();
                    runtime
                        .block_on(local_set.run_until(vm.evaluate_in_frame(&expr, 0)))
                        .map(|v| v.is_truthy())
                        .unwrap_or(true)
                } else {
                    true
                }
            }
        }
    }

    pub(crate) fn refresh_vm_function_breakpoints(&mut self) {
        let names = self.effective_function_breakpoint_names();
        if let Some(vm) = &mut self.vm {
            vm.set_function_breakpoints(names);
        }
    }

    fn effective_function_breakpoint_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .function_breakpoints
            .iter()
            .map(|fb| fb.name.clone())
            .collect();
        for name in &self.pending_step_boundary_functions {
            if !names.iter().any(|existing| existing == name) {
                names.push(name.clone());
            }
        }
        if self.stop_on_entry {
            names.extend(self.entry_function.clone());
        }
        names
    }

    /// Transition idle -> running. Snapshots breakpoint conditions and
    /// resets per-stop state; hit counts and trigger arming persist for the
    /// whole session. Caller sets the appropriate `step_mode` and
    /// VM step flag separately. Returns nothing -- actual stepping happens
    /// later when `main` polls `step_running_vm` between message drains.
    pub(crate) fn enter_running(&mut self) {
        self.bp_conditions = self
            .breakpoints
            .iter()
            .map(|bp| (bp.line, bp.condition.clone()))
            .collect();
        self.var_refs.clear();
        self.next_var_ref = 100;
        self.running = self.vm.is_some();
    }

    /// Replacing a breakpoint set allocates fresh ids, so hit counts and
    /// trigger arming keyed by a replaced id are stale. Line and function
    /// breakpoints share one id space; state for every live id survives.
    fn drop_stale_breakpoint_state(&mut self) {
        let live_ids: Vec<i64> = self
            .breakpoints
            .iter()
            .map(|bp| bp.id)
            .chain(self.function_breakpoints.iter().map(|fb| fb.id))
            .collect();
        self.bp_hit_counts.retain(|id, _| live_ids.contains(id));
        self.armed_breakpoints.retain(|id, _| live_ids.contains(id));
    }
}

/// Conditional-breakpoint evaluation outcome. Distinguishes "fire"
/// from "skip" so stepping can continue silently, and surfaces
/// expression errors separately so the IDE can render a diagnostic
/// without silently turning the breakpoint into a no-op.
pub(crate) enum BreakpointCondition {
    Fire,
    Skip,
    /// Expression evaluator returned an error; message goes to the
    /// Debug Console so the user can fix the typo.
    Error(String),
}

/// How the debugger should react to a breakpoint hit after all three
/// gating fields (`hitCondition`, `logMessage`, `condition`) are
/// honoured. A logpoint matches VS Code behavior: emit an `output`
/// event and continue without stopping.
pub(crate) enum BreakpointAction {
    /// Stop execution and emit a `stopped` event.
    Stop,
    /// Continue; do not notify the IDE.
    Skip,
    /// Do not stop, but emit the given interpolated log text as a DAP
    /// `output` event with category `console`.
    LogAndContinue(String),
    /// A gating expression errored; surface the diagnostic and skip.
    Diagnostic(String),
}

/// Parse a VS Code-style hit-condition expression.
/// Accepts `N`, `>=N`, `>N`, `%N`, `==N` (and the obvious `=N` alias).
/// Returns `None` on a malformed input so the caller can surface an
/// error instead of silently never firing.
pub(crate) fn hit_condition_matches(expr: &str, hit_count: u64) -> Option<bool> {
    let expr = expr.trim();
    if let Some(rest) = expr.strip_prefix(">=") {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count >= n);
    }
    if let Some(rest) = expr.strip_prefix("<=") {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count <= n);
    }
    if let Some(rest) = expr.strip_prefix("==") {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count == n);
    }
    if let Some(rest) = expr.strip_prefix('>') {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count > n);
    }
    if let Some(rest) = expr.strip_prefix('<') {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count < n);
    }
    if let Some(rest) = expr.strip_prefix('%') {
        let n = rest.trim().parse::<u64>().ok()?;
        if n == 0 {
            return None;
        }
        return Some(hit_count > 0 && hit_count.is_multiple_of(n));
    }
    if let Some(rest) = expr.strip_prefix('=') {
        return rest.trim().parse::<u64>().ok().map(|n| hit_count == n);
    }
    // Bare `N` — fire exactly on the Nth hit.
    expr.parse::<u64>().ok().map(|n| hit_count == n)
}

/// Look up the condition attached to the breakpoint at `line`, if any.
pub(crate) fn condition_for_line(
    bp_conditions: &[(i64, Option<String>)],
    line: i64,
) -> Option<&str> {
    bp_conditions
        .iter()
        .find(|(l, _)| *l == line)
        .and_then(|(_, c)| c.as_deref())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
}

/// Legacy wrapper retained for the conformance suite: evaluate the
/// condition against a pre-captured `variables` map using the minimal
/// `var <op> literal` parser. New code should route through
/// `Debugger::evaluate_condition` so arbitrary expressions work.
#[allow(dead_code)]
pub(crate) fn check_condition_literal(
    condition: &str,
    variables: &harn_vm::value::DictMap,
) -> Result<bool, String> {
    for op in &["==", "!=", ">=", "<=", ">", "<"] {
        if let Some((lhs, rhs)) = condition.split_once(op) {
            let lhs = lhs.trim();
            let rhs = rhs.trim().trim_matches('"');
            let lhs_val = variables
                .get(lhs)
                .ok_or_else(|| format!("Breakpoint condition references unknown variable '{lhs}'"))?
                .display();
            return match *op {
                "==" => Ok(lhs_val == rhs),
                "!=" => Ok(lhs_val != rhs),
                ">=" | "<=" | ">" | "<" => {
                    let lhs_num = lhs_val.parse::<f64>().map_err(|_| {
                        format!(
                            "Breakpoint condition expected numeric variable '{lhs}', got '{lhs_val}'"
                        )
                    })?;
                    let rhs_num = rhs.parse::<f64>().map_err(|_| {
                        format!("Breakpoint condition expected numeric literal, got '{rhs}'")
                    })?;
                    Ok(match *op {
                        ">=" => lhs_num >= rhs_num,
                        "<=" => lhs_num <= rhs_num,
                        ">" => lhs_num > rhs_num,
                        "<" => lhs_num < rhs_num,
                        _ => unreachable!(),
                    })
                }
                _ => unreachable!(),
            };
        }
    }

    if let Some(val) = variables.get(condition) {
        return Ok(val.is_truthy());
    }

    Err(format!(
        "Breakpoint condition '{condition}' could not be evaluated without a VM frame"
    ))
}

impl Debugger {
    /// Evaluate a breakpoint's condition expression against the live
    /// VM frame using the unified evaluator. Falls back to the legacy
    /// literal matcher only if the VM is mysteriously absent (which
    /// shouldn't happen when a breakpoint fires, but belt-and-braces).
    pub(crate) fn evaluate_condition(
        &mut self,
        bp_conditions: &[(i64, Option<String>)],
        line: i64,
        variables: &harn_vm::value::DictMap,
    ) -> BreakpointCondition {
        let Some(condition) = condition_for_line(bp_conditions, line) else {
            return BreakpointCondition::Fire;
        };
        let condition = condition.to_string();
        if self.vm.is_none() {
            return match check_condition_literal(&condition, variables) {
                Ok(true) => BreakpointCondition::Fire,
                Ok(false) => BreakpointCondition::Skip,
                Err(error) => BreakpointCondition::Error(error),
            };
        }
        match self.evaluate_expression_in_vm(&condition) {
            Ok(val) => {
                if val.is_truthy() {
                    BreakpointCondition::Fire
                } else {
                    BreakpointCondition::Skip
                }
            }
            Err(err) => BreakpointCondition::Error(err),
        }
    }

    /// Full breakpoint-hit decision: bumps the hit counter, checks
    /// `hitCondition`, then honours `logMessage` (don't stop) or the
    /// condition expression (stop if truthy). Returns the combined
    /// action so the caller can decide whether to emit a stopped
    /// event, a log line, or neither.
    ///
    /// Evaluated in order: (1) hit count → (2) log message if any →
    /// (3) condition expression. Each stage is independent; a
    /// breakpoint can combine all three.
    pub(crate) fn classify_breakpoint_hit(
        &mut self,
        line: i64,
        variables: &harn_vm::value::DictMap,
    ) -> BreakpointAction {
        // Find the matching breakpoint — there may be more than one on
        // a line in theory, but setBreakpoints de-dupes per file so in
        // practice the first match is authoritative.
        let Some(bp) = self.breakpoints.iter().find(|bp| bp.line == line).cloned() else {
            return BreakpointAction::Stop;
        };

        // Stage 0: triggered-breakpoint gate (#102). When this BP has
        // a `triggeredBy` list and none of the listed trigger ids
        // have fired yet, skip without bumping the hit counter. Once
        // a trigger fires, the BP is armed for the rest of the run.
        if let Some(ref triggers) = bp.triggered_by {
            let armed = self.armed_breakpoints.get(&bp.id).copied().unwrap_or(false);
            if !armed {
                // Check whether any trigger has fired since the run
                // started. The armed_breakpoints map tracks both
                // self-armed (after a trigger fires) and fire-history
                // for triggers themselves — a BP's id appears in the
                // map with `true` once it has fired at least once.
                let any_fired = triggers
                    .iter()
                    .any(|tid| self.armed_breakpoints.get(tid).copied().unwrap_or(false));
                if !any_fired {
                    return BreakpointAction::Skip;
                }
                // A trigger has fired — arm this BP and fall through
                // to the rest of the pipeline.
                self.armed_breakpoints.insert(bp.id, true);
            }
        }

        // Record this BP's fire so any BP that lists it in
        // triggeredBy arms on subsequent hits.
        self.armed_breakpoints.insert(bp.id, true);

        // Always bump the counter before gating. Mirrors VS Code: a
        // logpoint counts as a hit for hitCondition purposes even
        // though it won't stop.
        let hits = {
            let entry = self.bp_hit_counts.entry(bp.id).or_insert(0);
            *entry += 1;
            *entry
        };

        // Stage 1: hit-count gate.
        if let Some(ref expr) = bp.hit_condition {
            match hit_condition_matches(expr, hits) {
                Some(false) => return BreakpointAction::Skip,
                None => {
                    return BreakpointAction::Diagnostic(format!(
                        "Breakpoint hit-count expression '{expr}' at line {line} is \
                         malformed (expected N, >=N, >N, <N, <=N, ==N, or %N)"
                    ));
                }
                Some(true) => {}
            }
        }

        // Stage 2: condition gate. Runs even when a log message is
        // present so a conditional logpoint only fires its message
        // when the condition holds.
        let condition_ok =
            match self.evaluate_condition(&self.bp_conditions.clone(), line, variables) {
                BreakpointCondition::Fire => true,
                BreakpointCondition::Skip => false,
                BreakpointCondition::Error(msg) => {
                    return BreakpointAction::Diagnostic(msg);
                }
            };
        if !condition_ok {
            return BreakpointAction::Skip;
        }

        // Stage 3: logpoint rendering. Logpoints do not stop the VM.
        if let Some(template) = bp.log_message {
            return match self.render_logpoint_template(&template) {
                Ok(rendered) => BreakpointAction::LogAndContinue(rendered),
                Err(msg) => BreakpointAction::Diagnostic(msg),
            };
        }

        BreakpointAction::Stop
    }

    /// Expose the hit counter for a breakpoint id, for tests and the
    /// future DAP `breakpointLocations` enhancement.
    #[cfg(test)]
    pub(crate) fn breakpoint_hit_count(&self, id: i64) -> u64 {
        self.bp_hit_counts.get(&id).copied().unwrap_or(0)
    }

    /// Test-only escape hatch so the logpoint renderer unit tests can
    /// poke the private implementation without standing up a full VM.
    #[cfg(test)]
    pub(crate) fn render_logpoint_template_for_tests(
        &mut self,
        template: &str,
    ) -> Result<String, String> {
        self.render_logpoint_template(template)
    }

    /// Expand `{expr}` interpolations in a logpoint template. The
    /// template syntax matches VS Code: `{` opens an expression,
    /// `}` closes it, and `\{` / `\}` escape literal braces. The
    /// expression is evaluated with the unified evaluator so any
    /// Harn syntax works.
    fn render_logpoint_template(&mut self, template: &str) -> Result<String, String> {
        let mut out = String::with_capacity(template.len());
        let mut chars = template.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if matches!(chars.peek(), Some('{') | Some('}')) => {
                    // Emit the literal escaped brace.
                    out.push(chars.next().unwrap());
                }
                '{' => {
                    let mut expr = String::new();
                    let mut closed = false;
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            closed = true;
                            break;
                        }
                        expr.push(inner);
                    }
                    if !closed {
                        return Err(format!(
                            "Logpoint template missing closing '}}' for expression '{{{expr}'",
                        ));
                    }
                    if expr.trim().is_empty() {
                        out.push('{');
                        out.push('}');
                        continue;
                    }
                    match self.evaluate_expression_in_vm(&expr) {
                        Ok(val) => out.push_str(&val.display()),
                        Err(err) => out.push_str(&format!("<{err}>")),
                    }
                }
                other => out.push(other),
            }
        }
        Ok(out)
    }
}
