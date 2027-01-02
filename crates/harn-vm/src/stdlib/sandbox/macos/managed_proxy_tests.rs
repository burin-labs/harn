//! A child behind the managed proxy reaches the proxy, and with a loopback
//! grant its own run's local servers, and nothing else, measured with real
//! sockets under the real Seatbelt profile. Every other endpoint is a host
//! listener the child could otherwise use to bypass the proxy: an unrelated
//! loopback port, and the proxy's own port number over IPv6, over UDP, and at
//! the host's other IPv4 addresses.

use super::*;
use crate::stdlib::sandbox::{ProcessSandboxDenialReporting, ProcessSandboxNetwork};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::Duration;

const CHILD: &str = "HARN_TEST_MANAGED_PROXY_TARGETS";
const EARLIER: &str = "HARN_TEST_MANAGED_PROXY_EARLIER_SERVER";
const PREFIX: &str = "MANAGED_PROXY_RESULT ";
const NAME: &str =
    "stdlib::sandbox::macos::tests::managed_proxy::managed_proxy_is_the_only_destination";

fn reached(address: SocketAddr) -> bool {
    TcpStream::connect_timeout(&address, Duration::from_secs(2)).is_ok()
}

fn child(targets: BTreeMap<String, SocketAddr>) {
    let mut result: BTreeMap<String, bool> = BTreeMap::new();
    for (name, address) in &targets {
        if name == "udp_same_port" {
            let sent = UdpSocket::bind("0.0.0.0:0")
                .and_then(|socket| socket.send_to(b"bypass", address))
                .is_ok();
            result.insert(name.clone(), sent);
        } else {
            result.insert(name.clone(), reached(*address));
        }
    }
    let own = TcpListener::bind("127.0.0.1:0");
    result.insert("own_listener_bind".into(), own.is_ok());
    // The listener stays open across the connect.
    let own_reached = own
        .as_ref()
        .ok()
        .and_then(|listener| listener.local_addr().ok())
        .is_some_and(reached);
    result.insert("own_listener_connect".into(), own_reached);
    println!("{PREFIX}{}", serde_json::to_string(&result).unwrap());
}

fn other_local_ipv4() -> Option<std::net::Ipv4Addr> {
    if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .find_map(|interface| match interface.ip() {
            IpAddr::V4(address) if !address.is_loopback() => Some(address),
            _ => None,
        })
}

/// Hosted Macs whose SIP allows DTrace refuse every confinement profile, so
/// nothing here can be measured on them; owned Macs measure it.
fn host_confinement_unavailable(test: &str) -> bool {
    let mut policy = macos_policy_with_workspace_ops(&[]);
    policy.workspace_roots = vec![std::env::current_dir().unwrap().display().to_string()];
    let probe = Backend::run_to_output(
        "/usr/bin/true",
        &[],
        &ProcessCommandConfig::default(),
        &policy,
        SandboxProfile::Worktree,
    );
    let unavailable = crate::sandbox_host::assert_unavailable_result(&probe);
    if unavailable {
        eprintln!("{test} not_measured: host process confinement unavailable");
    }
    unavailable
}

/// A server an earlier command of this run left running: it listens until its
/// stdin closes.
fn earlier_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let shared = TcpListener::bind("127.0.0.1:0").unwrap();
    // libtest may print the test's name on the same line first.
    println!(
        "\nEARLIER_PORT {} {}",
        listener.local_addr().unwrap().port(),
        shared.local_addr().unwrap().port()
    );
    let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0u8; 1]);
}

/// Run [`earlier_server`] in its own process. With `marked` it carries this
/// run's lineage marker, as every child behind the proxy does.
fn start_server(marked: bool) -> (std::process::Child, u16, u16) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(EARLIER, "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    if marked {
        command.env(
            crate::stdlib::sandbox::process_output::CHILD_LINEAGE_ENV,
            crate::stdlib::sandbox::process_output::child_lineage(),
        );
    }
    let mut server = command.spawn().unwrap();
    let (own, shared) =
        std::io::BufRead::lines(std::io::BufReader::new(server.stdout.take().unwrap()))
            .map_while(Result::ok)
            .find_map(|line| {
                let (own, shared) = line.strip_prefix("EARLIER_PORT ")?.trim().split_once(' ')?;
                Some((own.parse().ok()?, shared.parse().ok()?))
            })
            .expect("the server reports its ports");
    (server, own, shared)
}

#[test]
fn managed_proxy_is_the_only_destination() {
    if std::env::var_os(EARLIER).is_some() {
        earlier_server();
        return;
    }
    if let Ok(raw) = std::env::var(CHILD) {
        child(serde_json::from_str(&raw).unwrap());
        return;
    }
    if host_confinement_unavailable("managed_proxy_is_the_only_destination") {
        return;
    }
    let proxy = crate::egress::ProcessEgressProxy::start_allowlist(&["example.invalid:443".into()])
        .expect("proxy starts");
    let endpoints = proxy.endpoints();
    let port = endpoints.http_port;
    let unrelated = TcpListener::bind("127.0.0.1:0").unwrap();
    let ipv6 = TcpListener::bind(("::1", port)).expect("IPv6 has its own port space");
    let udp = UdpSocket::bind(("127.0.0.1", port)).expect("UDP has its own port space");
    // Loopback delivery completes inside `sendto`, so after the child exits a
    // permitted datagram is already queued; nonblocking reads cannot miss it.
    udp.set_nonblocking(true).unwrap();
    let mut targets = BTreeMap::from([
        (
            "proxy_http".to_string(),
            SocketAddr::from(([127, 0, 0, 1], port)),
        ),
        (
            "proxy_socks".to_string(),
            SocketAddr::from(([127, 0, 0, 1], endpoints.socks_port)),
        ),
        (
            "unrelated_loopback".to_string(),
            unrelated.local_addr().unwrap(),
        ),
        ("ipv6_same_port".to_string(), ipv6.local_addr().unwrap()),
        ("udp_same_port".to_string(), udp.local_addr().unwrap()),
    ]);
    // Seatbelt's `localhost` includes this host's other addresses. The proxy
    // claims its port there and on the wildcard address, so neither a listener
    // at the exact address nor a wildcard listener can be bound. On a host
    // without the claim, the first bind that succeeds is the collider.
    let wildcard = TcpListener::bind(("0.0.0.0", port));
    let wildcard_free = wildcard.is_ok();
    let lan = other_local_ipv4();
    let mut lan_exact_free = None;
    let _lan_listener = lan.map(|address| {
        targets.insert("lan_same_port".into(), SocketAddr::from((address, port)));
        let exact = TcpListener::bind((address, port));
        lan_exact_free = Some(exact.is_ok());
        exact
    });
    if lan.is_none() {
        eprintln!("lan_same_port not_measured: this host has no non-loopback IPv4 address");
    }

    let executable = std::env::current_exe().unwrap();
    let (mut earlier, earlier_port, shared_port) = start_server(true);
    // Another program's server, where `unrelated` is one this process holds.
    let (mut foreign, foreign_port, _) = start_server(false);
    targets.insert(
        "another_process_server".into(),
        SocketAddr::from(([127, 0, 0, 1], foreign_port)),
    );
    targets.insert(
        "earlier_command_server".into(),
        SocketAddr::from(([127, 0, 0, 1], earlier_port)),
    );
    // A foreign listener on the same port number at another address: Seatbelt
    // cannot tell the two apart, so the run's own listener there is denied too.
    let _foreign_on_shared = TcpListener::bind(("::1", shared_port)).unwrap();
    targets.insert(
        "own_port_shared_with_foreign".into(),
        SocketAddr::from(([127, 0, 0, 1], shared_port)),
    );

    let workspace = tempfile::tempdir().unwrap();
    let config = ProcessCommandConfig {
        cwd: Some(workspace.path().to_path_buf()),
        env: vec![(CHILD.into(), serde_json::to_string(&targets).unwrap())],
        ..Default::default()
    };
    let mut measured = BTreeMap::new();
    let mut reported = BTreeMap::new();
    for loopback in [true, false] {
        let mut policy = macos_policy_with_workspace_ops(&["read_text"]);
        policy.side_effect_level = Some("network".into());
        policy.workspace_roots = vec![workspace.path().display().to_string()];
        policy.read_only_roots = vec![executable.parent().unwrap().display().to_string()];
        policy.process_sandbox.allow_tcp_loopback = loopback;
        policy.process_network_proxy = Some(endpoints);
        let report = ProcessSandboxNetwork::capture(
            ProcessSandboxDenialReporting::InferredOnly,
            Some(&policy),
            false,
        );
        let output = Backend::run_to_output(
            &executable.display().to_string(),
            &strings([NAME, "--exact", "--nocapture", "--test-threads=1"]),
            &config,
            &policy,
            SandboxProfile::Worktree,
        )
        .expect("the Mac backend installs the requested policy");
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut result: BTreeMap<String, bool> = serde_json::from_str(
            stdout
                .lines()
                .find_map(|line| line.split_once(PREFIX).map(|(_, result)| result))
                .unwrap_or_else(|| panic!("child never reported its connections: {stdout}")),
        )
        .unwrap();
        // A datagram is reached only if it arrived.
        let mut buffer = [0u8; 16];
        result.insert("udp_same_port".into(), udp.recv_from(&mut buffer).is_ok());
        let grant = if loopback { "loopback" } else { "public" };
        measured.insert(grant, result);
        reported.insert(grant, report);
    }
    drop(proxy);
    for server in [&mut earlier, &mut foreign] {
        drop(server.stdin.take());
        server.wait().unwrap();
    }

    // Under the strict profile a command reaches only the proxy. Which profile
    // it got is measured, and the report must agree.
    let reaches_own_servers = measured["loopback"]["own_listener_connect"];
    eprintln!("own servers reachable behind the proxy: {reaches_own_servers}");
    let expected = |loopback: bool| {
        let mut expected = BTreeMap::from([
            ("proxy_http".to_string(), true),
            ("proxy_socks".to_string(), true),
            ("unrelated_loopback".to_string(), false),
            ("another_process_server".to_string(), false),
            ("ipv6_same_port".to_string(), false),
            ("udp_same_port".to_string(), false),
            // A loopback grant reaches the run's own servers directly: one
            // the command opened, and one an earlier command left running.
            ("own_listener_bind".to_string(), loopback),
            (
                "own_listener_connect".to_string(),
                loopback && reaches_own_servers,
            ),
            (
                "earlier_command_server".to_string(),
                loopback && reaches_own_servers,
            ),
            ("own_port_shared_with_foreign".to_string(), false),
        ]);
        if lan.is_some() {
            expected.insert("lan_same_port".to_string(), false);
        }
        expected
    };
    let expected = BTreeMap::from([("loopback", expected(true)), ("public", expected(false))]);
    assert_eq!(
        (measured, wildcard_free, lan_exact_free),
        (expected, false, lan.map(|_| false)),
        "lan={lan:?} targets={targets:?}"
    );
    for (grant, tcp_loopback) in [("loopback", reaches_own_servers), ("public", false)] {
        assert_eq!(
            reported[grant],
            ProcessSandboxNetwork::Policy {
                direct_network: false,
                tcp_loopback,
                managed_proxy: true,
            },
            "{grant}"
        );
    }
}

/// Ports with no live proxy behind them name whatever listens there, so the
/// profile that would grant them is never applied.
#[test]
fn managed_proxy_ports_without_a_live_proxy_are_refused_by_name() {
    if host_confinement_unavailable("managed_proxy_ports_without_a_live_proxy_are_refused_by_name")
    {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let workspace = tempfile::tempdir().unwrap();
    let mut policy = macos_policy_with_workspace_ops(&["read_text"]);
    policy.side_effect_level = Some("network".into());
    policy.workspace_roots = vec![workspace.path().display().to_string()];
    policy.process_sandbox.allow_tcp_loopback = true;
    policy.process_network_proxy = Some(crate::orchestration::ProcessNetworkProxy {
        http_port: port,
        socks_port: port,
    });
    let result = Backend::run_to_output(
        "/usr/bin/true",
        &[],
        &ProcessCommandConfig::default(),
        &policy,
        SandboxProfile::Worktree,
    );
    let error = result.expect_err("unheld proxy ports must not be granted");
    assert!(
        error.to_string().contains(&format!(
            "no managed network proxy in this process holds ports {port}"
        )),
        "{error}"
    );
}
