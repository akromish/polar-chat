use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use polar_core::{
    Effort, Harness, HarnessEvent, ModelChoice, PermissionMode, Prompt, SessionHandle,
    SessionOptions, TurnOutcome,
};
use polar_harness_codex::CodexHarness;
use polar_harness_testkit::assert_harness_contract;

struct Fake {
    dir: tempfile::TempDir,
    harness: CodexHarness,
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
        env!("CARGO_BIN_EXE_fake-codex")
    ));
    let launcher = dir.path().join("codex");
    fs::write(&launcher, script).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    Fake {
        harness: CodexHarness::new(Some(launcher)),
        dir,
    }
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
fn follows_the_contract_when_it_has_to_ask() {
    let fake = fake("edit-allowed", &[("FAKE_AGENT_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, options(&fake.dir));
}

#[test]
fn a_crash_fails_the_turn_and_says_why() {
    let fake = fake("text-two-turns", &[("FAKE_AGENT_EXIT_AFTER_LINES", "6")]);
    let mut handle = fake.harness.start(options(&fake.dir)).unwrap();
    handle.session.send(&"hi".into()).unwrap();
    let TurnOutcome::Failed { message } = outcome(&handle, Duration::from_secs(10)) else {
        panic!("expected a failure");
    };
    assert!(message.contains("status 3"), "{message}");
    assert!(message.contains("simulated crash"), "{message}");
}

#[test]
fn lists_the_models_codex_offers() {
    let models = fake("models", &[]).harness.models().unwrap();
    assert!(models.len() > 1);
    assert_eq!(models.iter().filter(|model| model.is_default).count(), 1);
}

#[test]
fn answers_a_one_off_prompt_without_the_users_own_setup() {
    let fake = fake("title", &[]);
    let answer = fake.harness.complete(&Prompt {
        model: ModelChoice {
            model: "gpt-6-luna".into(),
            effort: Some(Effort::Low),
        },
        instructions: "Name this chat.".into(),
        text: "Polar bears?".into(),
    });
    assert_eq!(answer.unwrap(), "Polar bears");
    let args = fs::read_to_string(fake.dir.path().join("args")).unwrap();
    assert!(args.starts_with("app-server\n--disable\nhooks"), "{args}");
}

#[test]
fn a_missing_codex_says_how_to_fix_it() {
    let dir = tempfile::tempdir().unwrap();
    let harness = CodexHarness::new(None);
    let error = harness.start(options(&dir)).err().unwrap().to_string();
    assert!(error.contains("harness_paths"), "{error}");
    assert_eq!(harness.models().unwrap(), []);
}

#[test]
#[ignore = "calls a real model and uses real quota"]
fn live() {
    let dir = tempfile::tempdir().unwrap();
    let harness = CodexHarness::discover(std::env::var_os("POLAR_CODEX").map(Into::into));
    assert_harness_contract(&harness, options(&dir));
}
