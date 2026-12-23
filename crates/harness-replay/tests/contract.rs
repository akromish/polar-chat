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
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        },
    );
    let _ = fs::remove_dir_all(working_dir);
}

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
        let capabilities = Capabilities {
            plan: true,
            ..Capabilities::default()
        };
        if let Err(violation) = validate(&events, capabilities) {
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
