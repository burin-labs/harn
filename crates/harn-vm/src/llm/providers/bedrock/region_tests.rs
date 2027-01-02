//! These tests only build addresses. Nothing is sent.

use std::collections::BTreeMap;

use super::{bedrock_base_url, resolve_live_region, resolve_region};
use crate::security::session_environment::declare_session_environment_if_absent;
use crate::security::{EnvironmentPolicyKind, LauncherEnvironment};
use crate::value::VmError;

const MALFORMED: &[&str] = &[
    "us-east-1/",
    "us-east-1@",
    "us-east-1#",
    "us-east-1?",
    "us-east-1\\",
    "us-east-1.",
    "us-east-1:",
    "us east 1",
    "US-EAST-1",
    "-us-east-1",
    "us-east-1-",
];

/// The host a request would go to, or `None` when the region was refused.
fn host(region: Result<String, VmError>) -> Option<String> {
    let address = bedrock_base_url(&region.ok()?);
    let host = url::Url::parse(&address)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string));
    Some(host.unwrap_or(address))
}

/// Run `body` with only `inputs` in the environment.
fn with_environment<T: Send + 'static>(
    inputs: &[(&str, &str)],
    body: impl FnOnce(tokio::runtime::Runtime) -> T + Send + 'static,
) -> T {
    let mut snapshot: BTreeMap<String, String> = inputs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    snapshot.insert("AWS_EC2_METADATA_DISABLED".into(), "true".into());
    crate::runtime_stack::spawn(move || {
        let environment = LauncherEnvironment::from_snapshot(snapshot)
            .launch(EnvironmentPolicyKind::Inherited, Vec::new())
            .expect("made-up environment");
        let _environment = declare_session_environment_if_absent(environment);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        body(runtime)
    })
    .join()
    .expect("region thread")
}

/// Resolve both ways, for the catalog and for a live call.
fn hosts(route: Option<&str>, inputs: &[(&str, &str)]) -> [Option<String>; 2] {
    let route = route.map(str::to_string);
    with_environment(inputs, move |runtime| {
        [
            host(resolve_region(route.as_deref())),
            host(runtime.block_on(resolve_live_region(route.as_deref()))),
        ]
    })
}

/// The address the batch scripts build, empty when the region was refused.
fn batch_address(inputs: &[(&str, &str)]) -> String {
    with_environment(inputs, |runtime| {
        let chunk = crate::compile_source(
            r#"
import { __provider_base_url } from "std/cli/models/batch_transport"

fn main(harness: Harness) {
  harness.stdio.println(__provider_base_url(harness.env, "bedrock"))
}
"#,
        )
        .expect("batch script");
        let mut vm = crate::new_vm();
        crate::register_vm_stdlib(&mut vm);
        vm.set_harness(crate::Harness::real());
        runtime
            .block_on(tokio::task::LocalSet::new().run_until(vm.execute(&chunk)))
            .expect("batch address");
        vm.output().trim().to_string()
    })
}

const BATCH_SOURCES: &[&str] = &["HARN_BATCH_BEDROCK_REGION", "AWS_REGION"];

/// Every source a region can come from, each holding `region`.
fn hosts_by_source(region: &str) -> Vec<(&'static str, [Option<String>; 2])> {
    let files = tempfile::tempdir().expect("AWS files");
    let config = files.path().join("config");
    std::fs::write(&config, format!("[default]\nregion={region}\n")).expect("AWS config");
    let missing = files.path().join("credentials");
    let config = config.to_str().expect("config path");
    let missing = missing.to_str().expect("credentials path");
    let mut found = vec![("route", hosts(Some(region), &[]))];
    for name in super::BEDROCK_REGION_ENV_VARS {
        found.push((name, hosts(None, &[(name, region)])));
    }
    found.push((
        "profile",
        hosts(
            None,
            &[
                ("AWS_CONFIG_FILE", config),
                ("AWS_SHARED_CREDENTIALS_FILE", missing),
            ],
        ),
    ));
    found
}

#[test]
fn well_formed_regions_from_every_source_reach_amazon() {
    for region in ["us-east-1", "us-gov-west-1", "eusc-de-east-1"] {
        let expected = Some(format!("bedrock-runtime.{}.amazonaws.com", region));
        for (source, hosts) in hosts_by_source(region) {
            assert_eq!(hosts, [expected.clone(), expected.clone()], "{source}");
        }
    }
}

#[test]
fn malformed_regions_from_every_source_are_refused() {
    let accepted: Vec<_> = MALFORMED
        .iter()
        .flat_map(|region| {
            hosts_by_source(region)
                .into_iter()
                .filter(|(_, hosts)| hosts.iter().any(Option::is_some))
                .map(move |(source, hosts)| (*region, source, hosts))
        })
        .collect();
    assert!(accepted.is_empty(), "accepted: {accepted:#?}");
}

#[test]
fn batch_jobs_accept_well_formed_regions_from_every_source() {
    for source in BATCH_SOURCES {
        assert_eq!(
            batch_address(&[(source, "us-gov-west-1")]),
            "https://bedrock.us-gov-west-1.amazonaws.com",
            "{source}"
        );
    }
}

#[test]
fn batch_jobs_refuse_malformed_regions_from_every_source() {
    let accepted: Vec<_> = MALFORMED
        .iter()
        .flat_map(|region| BATCH_SOURCES.iter().map(move |source| (*source, *region)))
        .map(|input| (input, batch_address(&[input])))
        .filter(|(_, address)| !address.is_empty())
        .collect();
    assert!(accepted.is_empty(), "accepted: {accepted:#?}");
}

#[test]
fn a_refused_region_names_its_source_but_not_its_value() {
    let error = resolve_region(Some("us east 1"))
        .expect_err("malformed region")
        .to_string();
    assert!(error.contains("`region` option"), "{error}");
    assert!(!error.contains("us east 1"), "{error}");
}
