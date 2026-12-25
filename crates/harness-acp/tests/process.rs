use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use polar_core::{
    AgentCommand, Effort, Harness, HarnessEvent, HarnessId, ModelChoice, PermissionMode, Prompt,
    SessionHandle, SessionOptions, TurnOutcome,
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
fn lists_the_models_the_agent_offers_each_with_its_own_levels() {
    let received = tempfile::NamedTempFile::new().unwrap();
    let path = received.path().to_str().unwrap();
    let fake = fake("models", &[("FAKE_AGENT_RECEIVED_FILE", path)]);
    let models = fake.harness.models().unwrap();
    let names: Vec<&str> = models.iter().map(|model| model.name.as_str()).collect();
    assert_eq!(names, ["Scripted / Large", "Scripted / Small"]);
    let args = fs::read_to_string(fake.dir.path().join("args")).unwrap();
    assert_eq!(args, "acp");

    let levels = [Effort::Low, Effort::Medium, Effort::High];
    for model in &models {
        assert_eq!(model.efforts, levels, "{}", model.name);
        assert_eq!(
            model.default_effort, None,
            "OpenCode starts on a level of its own that has no name here"
        );
    }
    let asked: Vec<serde_json::Value> = fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|line: &serde_json::Value| line["method"] == "session/set_config_option")
        .map(|line| line["params"]["value"].clone())
        .collect();
    assert_eq!(
        asked,
        ["scripted/large", "scripted/small"],
        "the session is put back on the model it was on"
    );
    assert_eq!(
        fake.harness.title_model(),
        None,
        "only OpenCode is known to answer a one-off prompt"
    );
}

fn stand_in_opencode(dir: &tempfile::TempDir, fixture: &str) -> AcpHarness {
    let path = format!(
        "{}/tests/fixtures/{fixture}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let recorded = fs::read_to_string(path).unwrap();
    let printed: Vec<String> = recorded
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["dir"] == "out")
        .map(|line| line["line"].to_string())
        .collect();
    fs::write(dir.path().join("printed"), printed.join("\n") + "\n").unwrap();
    let here = dir.path().display();
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{here}/args'\n\
         case \"$1\" in run)\n\
         printf '%s' \"$OPENCODE_CONFIG_CONTENT\" > '{here}/config'\n\
         cat '{here}/printed';;\nesac\n"
    );
    let launcher = dir.path().join("opencode");
    fs::write(&launcher, script).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    AcpHarness::opencode(Some(launcher)).unwrap()
}

fn naming() -> Prompt {
    Prompt {
        model: ModelChoice {
            model: "scripted/small".into(),
            effort: None,
        },
        instructions: "Name this chat.".into(),
        text: "<message>\nFix the login bug\n</message>".into(),
    }
}

#[test]
fn opencode_answers_a_one_off_prompt_and_leaves_no_session_behind() {
    let dir = tempfile::tempdir().unwrap();
    let opencode = stand_in_opencode(&dir, "complete");
    assert_eq!(opencode.complete(&naming()).unwrap(), "A title");

    let args = fs::read_to_string(dir.path().join("args")).unwrap();
    let ran: Vec<&str> = args.lines().collect();
    assert!(ran[0].starts_with("run --standalone --agent title --model scripted/small"));
    assert!(
        ran.last()
            .unwrap()
            .starts_with("--standalone session delete ses_"),
        "{ran:?}"
    );
    let config = fs::read_to_string(dir.path().join("config")).unwrap();
    let config: serde_json::Value = serde_json::from_str(&config).unwrap();
    assert_eq!(config["agent"]["title"]["permission"]["*"], "deny");
}

#[test]
fn a_refused_one_off_prompt_fails_and_its_session_still_goes() {
    let dir = tempfile::tempdir().unwrap();
    let opencode = stand_in_opencode(&dir, "complete-refused");
    let refusal = opencode.complete(&naming()).unwrap_err().to_string();
    assert!(refusal.contains("Model unavailable"), "{refusal}");
    let args = fs::read_to_string(dir.path().join("args")).unwrap();
    assert!(args.contains("session delete ses_"), "{args}");

    let agent = fake("models", &[]);
    assert!(
        agent.harness.complete(&naming()).is_err(),
        "another agent has no way to answer one"
    );
}

#[test]
#[ignore = "calls a real model and uses real quota"]
fn live() {
    let dir = tempfile::tempdir().unwrap();
    let harness = AcpHarness::opencode(std::env::var_os("POLAR_OPENCODE").map(Into::into)).unwrap();
    assert_harness_contract(&harness, options(&dir));
}
