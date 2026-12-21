use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use polar_core::{
    AgentCommand, Harness, HarnessEvent, HarnessId, PermissionMode, SessionHandle, SessionOptions,
    TurnOutcome,
};
use polar_harness_acp::AcpHarness;
use polar_harness_testkit::assert_harness_contract;

struct Fake {
    dir: tempfile::TempDir,
    harness: AcpHarness,
}

fn fake(fixture: &str, settings: &[(&str, &str)]) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let mut script = format!(
        "#!/bin/sh\nexport FAKE_AGENT_TRANSCRIPT='{}/tests/fixtures/{fixture}.jsonl'\n\
         export FAKE_AGENT_ARGS_FILE='{}'\n",
        env!("CARGO_MANIFEST_DIR"),
        dir.path().join("args").display()
    );
    for (name, value) in settings {
        script.push_str(&format!("export {name}='{value}'\n"));
    }
    script.push_str(&format!(
        "exec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_fake-acp")
    ));
    let launcher = dir.path().join("agent");
    fs::write(&launcher, script).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    Fake {
        harness: harness(launcher),
        dir,
    }
}

fn harness(command: PathBuf) -> AcpHarness {
    AcpHarness::new(
        HarnessId::new("agent"),
        AgentCommand {
            name: Some("Agent".into()),
            command,
            args: vec!["acp".into()],
        },
    )
}

fn options(dir: &tempfile::TempDir) -> SessionOptions {
    let working_dir = dir.path().join("work");
    fs::create_dir_all(&working_dir).unwrap();
    SessionOptions {
        working_dir,
        model: None,
        effort: None,
        toggles: Vec::new(),
        resume: None,
        rewind: false,
        permission_mode: PermissionMode::Ask,
        tools: None,
    }
}

fn outcome(handle: &SessionHandle, patience: Duration) -> TurnOutcome {
    let deadline = Instant::now() + patience;
    loop {
        match handle.events.try_recv() {
            Ok(HarnessEvent::TurnEnded { outcome }) => return outcome,
            Ok(_) => {}
            Err(error) if error.is_closed() => panic!("the session closed early"),
            Err(_) => {
                assert!(Instant::now() < deadline, "timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[test]
fn follows_the_harness_contract() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, options(&fake.dir));
}

#[test]
fn only_opencode_is_known_to_take_a_steer() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert!(!fake.harness.capabilities().steer);
    let opencode = AcpHarness::opencode(Some(fake.dir.path().join("agent"))).unwrap();
    assert!(opencode.capabilities().steer);
    assert_harness_contract(&opencode, options(&fake.dir));
}

#[test]
fn follows_the_contract_when_it_has_to_ask() {
    let fake = fake("edit-allowed", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, options(&fake.dir));
}

#[test]
fn a_crash_fails_the_turn_and_says_why() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_EXIT_AFTER_LINES", "4")]);
    let mut handle = fake.harness.start(options(&fake.dir)).unwrap();
    handle.session.send(&"hi".into()).unwrap();
    let TurnOutcome::Failed { message } = outcome(&handle, Duration::from_secs(10)) else {
        panic!("expected a failure");
    };
    assert!(message.contains("status 3"), "{message}");
    assert!(message.contains("simulated crash"), "{message}");
}

#[test]
fn lists_the_models_the_agent_offers() {
    let fake = fake("models", &[]);
    let models = fake.harness.models().unwrap();
    let names: Vec<&str> = models.iter().map(|model| model.name.as_str()).collect();
    assert_eq!(names, ["Scripted/Large", "Scripted/Small"]);
    let args = fs::read_to_string(fake.dir.path().join("args")).unwrap();
    assert_eq!(args, "acp");
}

#[test]
#[ignore = "calls a real model and uses real quota"]
fn live() {
    let dir = tempfile::tempdir().unwrap();
    let harness = AcpHarness::opencode(std::env::var_os("POLAR_OPENCODE").map(Into::into)).unwrap();
    assert_harness_contract(&harness, options(&dir));
}
