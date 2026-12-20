//! The replay harness, and every bundled script, must follow the contract
//! real adapters are held to.

use std::fs;
use std::path::Path;
use std::time::Duration;

use polar_core::{Capabilities, HarnessEvent, PermissionMode, SessionOptions};
use polar_harness_replay::ReplayHarness;
use polar_harness_testkit::{assert_harness_contract, validate};

#[test]
fn replay_harness_follows_the_contract() {
    let working_dir = tempfile_dir();
    assert_harness_contract(
        &ReplayHarness::demo(Duration::ZERO),
        SessionOptions {
            working_dir: working_dir.clone(),
            model: None,
            resume: None,
            permission_mode: PermissionMode::Ask,
        },
    );
    let _ = fs::remove_dir_all(working_dir);
}

/// A script that ends mid-turn is fine; one that breaks a rule is not.
#[test]
fn every_bundled_script_is_a_valid_event_stream() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut checked = 0;
    for entry in fs::read_dir(&fixtures).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
        {
            continue;
        }
        let events: Vec<HarnessEvent> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if let Err(violation) = validate(&events, Capabilities::default()) {
            panic!("{}: {violation}", path.display());
        }
        checked += 1;
    }
    assert!(checked > 0, "no scripts found in {}", fixtures.display());
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("polar-replay-contract-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}
