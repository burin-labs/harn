//! End-to-end smoke test that drives the real `harn-dap` binary over stdio,
//! speaking the `Content-Length`-framed Debug Adapter Protocol exactly as an
//! editor would. This is deliberately a black-box test against the spawned
//! process (not the in-crate `Debugger` API) so it exercises the actual
//! transport: the stdin reader thread, frame parsing, the interleaved
//! step/drain loop, and stdout framing/flushing.
//!
//! It proves the debugger works — not just compiles — by hitting a breakpoint,
//! reading back a live local variable's value, then running to completion. If
//! any of those regress, this test fails instead of the debugger silently
//! rotting behind the (unpublished) VS Code extension.

use std::io::BufReader;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

fn harn_dap_bin() -> String {
    std::env::var("CARGO_BIN_EXE_harn-dap")
        .or_else(|_| std::env::var("NEXTEST_BIN_EXE_harn-dap"))
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_harn-dap").to_string())
}

/// Per-message read bound. Generous — this catches a *wedged* adapter (the
/// failure mode this smoke test exists to detect), not slow-but-working
/// responses. A dedicated reader thread feeds an mpsc channel so we block on
/// `recv_timeout` rather than polling a wall clock (which the flaky-test lint
/// forbids, and rightly so).
const RECV_BUDGET: Duration = Duration::from_secs(30);
const STARTUP_BUDGET: Duration = Duration::from_mins(2);

/// A DAP client speaking to a spawned `harn-dap` over its stdio pipes.
struct DapClient {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    seq: i64,
}

/// Read exactly one `Content-Length`-framed DAP message from `stdout`.
/// Returns `None` at EOF or on a malformed frame so the reader thread can
/// exit cleanly (closing the channel).
fn read_message(stdout: &mut BufReader<ChildStdout>) -> Option<Value> {
    let body = harn_dap::framing::read_frame(stdout).ok()??;
    serde_json::from_slice(&body).ok()
}

impl DapClient {
    fn spawn() -> Self {
        Self::spawn_with_env(&[])
    }

    fn spawn_with_env(environment: &[(&str, &str)]) -> Self {
        let mut command = Command::new(harn_dap_bin());
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (name, value) in environment {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("spawn harn-dap binary");
        let stdin = child.stdin.take().expect("child stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("child stdout"));
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Some(msg) = read_message(&mut stdout) {
                if tx.send(msg).is_err() {
                    break; // client dropped
                }
            }
        });
        DapClient {
            child,
            stdin,
            rx,
            seq: 0,
        }
    }

    fn send(&mut self, command: &str, arguments: Value) {
        self.seq += 1;
        let mut msg = json!({ "seq": self.seq, "type": "request", "command": command });
        if !arguments.is_null() {
            msg["arguments"] = arguments;
        }
        let body = serde_json::to_vec(&msg).unwrap();
        harn_dap::framing::write_frame(&mut self.stdin, &body).unwrap();
    }

    /// Block for messages until `pred` matches, returning that message. Fails
    /// the test (rather than hanging forever) if no message arrives within the
    /// budget or the adapter closes its stdout first.
    fn read_until(&mut self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            match self.rx.recv_timeout(RECV_BUDGET) {
                Ok(msg) if pred(&msg) => return msg,
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for {what}; adapter produced no matching message")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("adapter closed stdout before producing {what}")
                }
            }
        }
    }

    /// Give process startup its own generous budget rather than folding it into
    /// a per-message deadline. Nextest owns the still-longer outer wedge ceiling
    /// for this subprocess test; once the adapter responds, `read_until` keeps
    /// the tighter per-message bound.
    fn read_until_started(&mut self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        loop {
            match self.rx.recv_timeout(STARTUP_BUDGET) {
                Ok(msg) if pred(&msg) => return msg,
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for {what} during adapter startup")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("adapter closed stdout before producing {what}")
                }
            }
        }
    }
}

impl Drop for DapClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_event(msg: &Value, name: &str) -> bool {
    msg["type"] == "event" && msg["event"] == name
}

fn is_response(msg: &Value, command: &str) -> bool {
    msg["type"] == "response" && msg["command"] == command
}

#[test]
fn dap_stdio_hits_breakpoint_and_reads_a_local_variable() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("smoke.harn");
    // Line 2 binds `x = 42`; line 4 (`log(y)`) is where we break — by then
    // both `x` and `y` are in scope.
    std::fs::write(
        &program,
        "pipeline test(harness: Harness, task: unknown) {\n  const x = 42\n  const y = x + 1\n  harness.stdio.log(y)\n}\n",
    )
    .unwrap();
    let program_path = program.to_string_lossy().to_string();
    let break_line = 4;

    let mut dap = DapClient::spawn();

    // initialize -> response + `initialized` event.
    dap.send(
        "initialize",
        json!({ "adapterID": "harn", "linesStartAt1": true, "columnsStartAt1": true }),
    );
    let init_resp = dap.read_until_started("initialize response", |m| is_response(m, "initialize"));
    assert_eq!(init_resp["success"], json!(true), "initialize must succeed");
    dap.read_until("initialized event", |m| is_event(m, "initialized"));

    // setBreakpoints before launch so the compiled program registers them.
    dap.send(
        "setBreakpoints",
        json!({
            "source": { "path": program_path },
            "breakpoints": [ { "line": break_line } ],
        }),
    );
    let bp_resp = dap.read_until("setBreakpoints response", |m| {
        is_response(m, "setBreakpoints")
    });
    let verified = &bp_resp["body"]["breakpoints"][0];
    assert_eq!(verified["verified"], json!(true), "breakpoint must verify");
    assert_eq!(verified["line"], json!(break_line));

    // launch + configurationDone drive the VM into its run loop.
    dap.send(
        "launch",
        json!({ "program": program_path, "stopOnEntry": false }),
    );
    dap.read_until("launch response", |m| is_response(m, "launch"));
    dap.send("configurationDone", Value::Null);

    // The interleaved step loop must stop at our breakpoint on its own —
    // no further client input needed.
    let stopped = dap.read_until("stopped event", |m| is_event(m, "stopped"));
    assert_eq!(
        stopped["body"]["reason"],
        json!("breakpoint"),
        "must stop for a breakpoint, got: {stopped}"
    );

    dap.send("stackTrace", json!({ "threadId": 1 }));
    let stack = dap.read_until("stackTrace response", |m| is_response(m, "stackTrace"));
    let frames = stack["body"]["stackFrames"]
        .as_array()
        .expect("stackFrames");
    assert_eq!(frames[0]["line"], json!(break_line), "{stack}");
    let frame_id = frames[0]["id"].as_i64().expect("frame id");

    // scopes: a Locals scope backed by variablesReference 1.
    dap.send("scopes", json!({ "frameId": frame_id }));
    let scopes = dap.read_until("scopes response", |m| is_response(m, "scopes"));
    let locals = scopes["body"]["scopes"]
        .as_array()
        .expect("scopes")
        .iter()
        .find(|s| s["name"] == "Locals")
        .expect("a Locals scope");
    let vars_ref = locals["variablesReference"]
        .as_i64()
        .expect("variablesReference");

    // variables: the live locals map must carry `x == 42` — the behavioral
    // proof that the debugger observed real VM state at the stop.
    dap.send("variables", json!({ "variablesReference": vars_ref }));
    let vars = dap.read_until("variables response", |m| is_response(m, "variables"));
    let list = vars["body"]["variables"].as_array().expect("variables");
    let x = list
        .iter()
        .find(|v| v["name"] == "x")
        .unwrap_or_else(|| panic!("local `x` missing from {list:?}"));
    assert_eq!(
        x["value"],
        json!("42"),
        "local `x` should read 42 at the breakpoint"
    );

    // continue -> the program runs to completion and terminates.
    dap.send("continue", json!({ "threadId": 1 }));
    dap.read_until("terminated event", |m| is_event(m, "terminated"));
}

#[cfg(unix)]
#[test]
fn dap_stdio_keeps_sdk_input_in_vm() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("credential-boundary.harn");
    std::fs::write(
        &program,
        "pipeline test(harness: Harness, task: unknown) {\n  harness.stdio.log(harness.env.get(\"AWS_PROFILE\") == \"dap-test-profile\")\n}\n",
    )
    .unwrap();

    let mut dap = DapClient::spawn_with_env(&[("AWS_PROFILE", "dap-test-profile")]);
    dap.send("initialize", json!({ "adapterID": "harn" }));
    let initialized =
        dap.read_until_started("initialize response", |m| is_response(m, "initialize"));
    assert_eq!(initialized["success"], json!(true));
    dap.send(
        "launch",
        json!({ "program": program, "stopOnEntry": false }),
    );
    let launched = dap.read_until("launch response or compilation error", |m| {
        is_response(m, "launch") || is_event(m, "output")
    });
    assert!(
        is_response(&launched, "launch"),
        "unexpected launch output: {launched}"
    );
    assert_eq!(launched["success"], json!(true));
    dap.send("configurationDone", Value::Null);

    let in_process = dap.read_until("in-process SDK input or execution failure", |m| {
        is_event(m, "output") || is_event(m, "terminated")
    });
    assert_eq!(in_process["body"]["category"], "stdout", "{in_process}");
    assert_eq!(in_process["body"]["output"], "[harn] true\n");
    dap.read_until("terminated event", |m| is_event(m, "terminated"));
}

const MAIN_PROGRAM: &str = "\
fn twice(value: int) -> int {
  const result = value * 2
  return result
}

fn main(harness: Harness) {
  const first = 1
  const second = twice(first)
  harness.stdio.log(second)
}
";

/// Launch `source` with breakpoints. Returns the adapter, and what it answered
/// for each breakpoint.
fn launch(
    dir: &std::path::Path,
    source: &str,
    breakpoints: &Value,
    stop_on_entry: bool,
) -> (DapClient, Vec<Value>) {
    let program = dir.join("program.harn");
    std::fs::write(&program, source).unwrap();
    let mut dap = DapClient::spawn();
    dap.send("initialize", json!({ "adapterID": "harn" }));
    dap.read_until_started("initialize response", |m| is_response(m, "initialize"));
    dap.send(
        "setBreakpoints",
        json!({ "source": { "path": program }, "breakpoints": breakpoints }),
    );
    let answer = dap.read_until("setBreakpoints response", |m| {
        is_response(m, "setBreakpoints")
    });
    dap.send(
        "launch",
        json!({ "program": program, "stopOnEntry": stop_on_entry }),
    );
    dap.read_until("launch response", |m| is_response(m, "launch"));
    dap.send("configurationDone", Value::Null);
    let answers = answer["body"]["breakpoints"].as_array().unwrap().clone();
    (dap, answers)
}

/// The reason of the next stop, and the line of each frame, innermost first. A
/// program that ran to its end has the reason "terminated".
fn next_stop(dap: &mut DapClient) -> (String, Vec<i64>) {
    let event = dap.read_until("stopped or terminated event", |m| {
        is_event(m, "stopped") || is_event(m, "terminated")
    });
    if is_event(&event, "terminated") {
        return ("terminated".to_string(), vec![0]);
    }
    dap.send("stackTrace", json!({ "threadId": 1 }));
    let stack = dap.read_until("stackTrace response", |m| is_response(m, "stackTrace"));
    let lines = stack["body"]["stackFrames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| frame["line"].as_i64().unwrap())
        .collect();
    let reason = event["body"]["reason"].as_str().unwrap().to_string();
    (reason, lines)
}

#[test]
fn breakpoints_stop_in_main_and_in_a_function_it_calls() {
    let dir = tempfile::tempdir().unwrap();
    let breakpoints = json!([{ "line": 3 }, { "line": 8 }]);
    let (mut dap, answers) = launch(dir.path(), MAIN_PROGRAM, &breakpoints, false);
    assert!(
        answers.iter().all(|bp| bp["verified"] == true),
        "{answers:?}"
    );

    let (reason, lines) = next_stop(&mut dap);
    assert_eq!((reason.as_str(), lines[0]), ("breakpoint", 8));
    dap.send("continue", json!({ "threadId": 1 }));
    let (reason, lines) = next_stop(&mut dap);
    assert_eq!((reason.as_str(), &lines[..2]), ("breakpoint", &[3, 8][..]));
    dap.send("continue", json!({ "threadId": 1 }));
    assert_eq!(next_stop(&mut dap).0, "terminated");
}

#[test]
fn stop_on_entry_stops_at_the_first_line_and_steps_from_there() {
    let pipeline = "pipeline test(harness: Harness, task: unknown) {\n  const x = 1\n  const y = x + 1\n  harness.stdio.log(y)\n}\n";
    for (source, first) in [(MAIN_PROGRAM, 7), (pipeline, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut dap, _) = launch(dir.path(), source, &json!([]), true);

        let (reason, lines) = next_stop(&mut dap);
        assert_eq!((reason.as_str(), lines[0]), ("entry", first));
        dap.send("next", json!({ "threadId": 1 }));
        let (reason, lines) = next_stop(&mut dap);
        assert_eq!((reason.as_str(), lines[0]), ("step", first + 1));
        dap.send("continue", json!({ "threadId": 1 }));
        assert_eq!(next_stop(&mut dap).0, "terminated");
    }
}

/// The condition is looked up by line, so the stop has to know its own.
#[test]
fn a_condition_decides_whether_a_breakpoint_stops() {
    let pipeline = "pipeline test(harness: Harness, task: unknown) {\n  const first = 1\n  const y = first + 1\n  harness.stdio.log(y)\n}\n";
    for (source, line) in [(MAIN_PROGRAM, 8), (pipeline, 3)] {
        for (condition, expected) in [("first == 1", "breakpoint"), ("first == 2", "terminated")] {
            let dir = tempfile::tempdir().unwrap();
            let breakpoints = json!([{ "line": line, "condition": condition }]);
            let (mut dap, _) = launch(dir.path(), source, &breakpoints, false);
            assert_eq!(next_stop(&mut dap).0, expected, "{condition}");
        }
    }
}

#[test]
fn a_breakpoint_that_cannot_stop_is_not_verified() {
    let dir = tempfile::tempdir().unwrap();
    let breakpoints = json!([{ "line": 5 }, { "line": 8 }, { "line": 400 }]);
    let (_dap, answers) = launch(dir.path(), MAIN_PROGRAM, &breakpoints, false);
    let verified: Vec<_> = answers.iter().map(|bp| bp["verified"] == true).collect();
    assert_eq!(verified, [false, true, false], "{answers:?}");
    assert!(answers[0]["message"].is_string(), "{answers:?}");
}

#[test]
fn function_breakpoints_are_checked_against_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("program.harn");
    std::fs::write(&program, MAIN_PROGRAM).unwrap();
    let mut dap = DapClient::spawn();
    dap.send("initialize", json!({ "adapterID": "harn" }));
    dap.read_until_started("initialize response", |m| is_response(m, "initialize"));
    dap.send(
        "setFunctionBreakpoints",
        json!({ "breakpoints": [{ "name": "twice" }, { "name": "thrice" }] }),
    );
    let answer = dap.read_until("setFunctionBreakpoints response", |m| {
        is_response(m, "setFunctionBreakpoints")
    });
    for breakpoint in answer["body"]["breakpoints"].as_array().unwrap() {
        assert_eq!(breakpoint["verified"], false, "nothing is loaded: {answer}");
    }
    dap.send("launch", json!({ "program": program }));
    for expected in [true, false] {
        let event = dap.read_until("breakpoint event", |m| is_event(m, "breakpoint"));
        assert_eq!(event["body"]["breakpoint"]["verified"], expected, "{event}");
    }
    dap.send("configurationDone", Value::Null);
    let (reason, lines) = next_stop(&mut dap);
    assert_eq!((reason.as_str(), lines[0]), ("function breakpoint", 2));
}

/// The lines a program stops on with a breakpoint, until it ends.
fn stops(dap: &mut DapClient) -> Vec<i64> {
    let mut lines = Vec::new();
    loop {
        let (reason, frames) = next_stop(dap);
        if reason == "terminated" {
            return lines;
        }
        lines.push(frames[0]);
        assert!(lines.len() < 50, "{lines:?}");
        dap.send("continue", json!({ "threadId": 1 }));
    }
}

#[test]
fn a_loop_on_one_line_stops_in_every_round() {
    let source = "\
fn twice(value: int) -> int {
  return value * 2
}

fn main(harness: Harness) {
  for x in [1, 2, 3] { twice(x) }
  harness.stdio.log(\"done\")
}
";
    let dir = tempfile::tempdir().unwrap();
    let (mut dap, _) = launch(dir.path(), source, &json!([{ "line": 6 }]), false);
    // Three rounds, and the check that ends the loop.
    assert_eq!(stops(&mut dap), [6; 4]);

    let (mut dap, _) = launch(
        dir.path(),
        source,
        &json!([{ "line": 2 }, { "line": 6 }]),
        false,
    );
    assert_eq!(stops(&mut dap), [6, 2, 6, 2, 6, 2, 6]);

    let without_a_call = "\
fn main(harness: Harness) {
  let sum = 0
  for x in [1, 2, 3] { sum = sum + x }
  harness.stdio.log(sum)
}
";
    let dir = tempfile::tempdir().unwrap();
    let (mut dap, _) = launch(dir.path(), without_a_call, &json!([{ "line": 3 }]), false);
    assert_eq!(stops(&mut dap), [3; 4]);
}

#[test]
fn a_recursive_call_stops_in_every_call() {
    let source = "\
fn total(value: int) -> int {
  if value == 0 {
    return 0
  }
  return value + total(value - 1)
}

fn main(harness: Harness) {
  harness.stdio.log(total(3))
}
";
    let dir = tempfile::tempdir().unwrap();
    let (mut dap, _) = launch(dir.path(), source, &json!([{ "line": 5 }]), false);
    assert_eq!(stops(&mut dap), [5; 3], "once for 3, 2 and 1");

    let on_one_line = "\
fn total(value: int) -> int { if value == 0 { return 0 }; return value + total(value - 1) }

fn main(harness: Harness) {
  harness.stdio.log(total(3))
}
";
    let dir = tempfile::tempdir().unwrap();
    let (mut dap, _) = launch(dir.path(), on_one_line, &json!([{ "line": 1 }]), false);
    assert_eq!(
        stops(&mut dap),
        [1; 5],
        "the definition, then 3, 2, 1 and 0"
    );
}

/// Neither imported file has a `main` or a pipeline.
fn stops_in_imported_files(opened_as: &std::path::Path, dir: &std::path::Path) {
    let inner = dir.join("inner.harn");
    let middle = dir.join("lib").join("middle.harn");
    std::fs::create_dir(dir.join("lib")).unwrap();
    let program = dir.join("program.harn");
    std::fs::write(
        &inner,
        "pub fn twice(value: int) -> int {\n  const result = value * 2\n  return result\n}\n",
    )
    .unwrap();
    std::fs::write(
        &middle,
        "import { twice } from \"../inner\"\n\npub fn four_times(value: int) -> int {\n  const half = twice(value)\n  return twice(half)\n}\n",
    )
    .unwrap();
    std::fs::write(
        &program,
        "import { four_times } from \"./lib/middle\"\n\nfn main(harness: Harness) {\n  harness.stdio.log(four_times(1))\n}\n",
    )
    .unwrap();
    let mut dap = DapClient::spawn();
    dap.send("initialize", json!({ "adapterID": "harn" }));
    dap.read_until_started("initialize response", |m| is_response(m, "initialize"));
    for (file, line) in [("inner.harn", 2), ("lib/middle.harn", 5)] {
        let file = opened_as.join(file);
        dap.send(
            "setBreakpoints",
            json!({ "source": { "path": file }, "breakpoints": [{ "line": line }] }),
        );
        let answer = dap.read_until("setBreakpoints response", |m| {
            is_response(m, "setBreakpoints")
        });
        assert_eq!(
            answer["body"]["breakpoints"][0]["verified"], true,
            "{answer}"
        );
    }
    dap.send("launch", json!({ "program": program }));
    dap.read_until("launch response", |m| is_response(m, "launch"));
    dap.send("configurationDone", Value::Null);
    assert_eq!(stops(&mut dap), [2, 5, 2], "{}", opened_as.display());
}

#[test]
fn breakpoints_stop_in_imported_files() {
    let dir = tempfile::tempdir().unwrap();
    stops_in_imported_files(dir.path(), dir.path());
}

/// The client opened the folder through a link, and the program runs under its
/// real path.
#[cfg(unix)]
#[test]
fn breakpoints_stop_in_a_folder_opened_through_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    stops_in_imported_files(&link, &real);
}
