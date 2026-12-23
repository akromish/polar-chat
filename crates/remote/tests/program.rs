use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use polar_core::{ThreadId, paths::DATA_DIR_ENV};
use polar_remote::wire::{MARKER, ToApp, ToHost, read_frame, write_frame};
use polar_remote::{Greeting, Naming, PROTOCOL, Welcome};

const NO_REAL_HARNESS: &str = r#"{ "harness_paths": {
    "claude": "/usr/bin/false", "codex": "/usr/bin/false", "opencode": "/usr/bin/false"
} }"#;

const PROGRAM: &str = env!("CARGO_BIN_EXE_polar-code-host");

struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("polar")
            .tempdir_in("/tmp")
            .unwrap();
        let machine = Self { dir };
        fs::create_dir_all(machine.folder()).unwrap();
        fs::write(machine.folder().join("settings.json"), NO_REAL_HARNESS).unwrap();
        machine
    }

    fn command(&self, argument: &str) -> Command {
        let mut command = Command::new(PROGRAM);
        command
            .arg(argument)
            .env(DATA_DIR_ENV, self.dir.path())
            .env("HOME", self.dir.path())
            .env("SHELL", "/bin/sh");
        command
    }

    fn run(&self, argument: &str) -> Output {
        self.command(argument).output().unwrap()
    }

    fn says(&self, argument: &str) -> String {
        String::from_utf8(self.run(argument).stdout).unwrap()
    }

    fn folder(&self) -> std::path::PathBuf {
        self.dir.path().join("host")
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.run("stop");
    }
}

fn attach(machine: &Machine) -> (Child, Welcome) {
    let mut child = machine
        .command("attach")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim_end(), MARKER);
    let greeting = Greeting {
        protocol: PROTOCOL,
        client: ThreadId::generate().to_string(),
        folder: "~/git".into(),
        naming: Naming::default(),
    };
    write_frame(child.stdin.as_mut().unwrap(), &ToHost::Hello(greeting)).unwrap();
    let Some(ToApp::Welcome(welcome)) = read_frame(&mut reader).unwrap() else {
        panic!("the host greets first");
    };
    child.stdout = Some(reader.into_inner());
    (child, *welcome)
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_host_outlives_the_connection_that_started_it() {
    let machine = Machine::new();
    assert_eq!(machine.says("status"), "not running\n");

    let (mut first, welcome) = attach(&machine);
    assert_eq!(welcome.folder, machine.dir.path().join("git"));
    assert!(!welcome.harnesses.is_empty());
    drop(first.stdin.take());
    let ended = Instant::now() + Duration::from_secs(5);
    while first.try_wait().unwrap().is_none() {
        assert!(Instant::now() < ended, "the connection never ended");
        thread::sleep(Duration::from_millis(5));
    }

    let (mut second, again) = attach(&machine);
    assert_eq!(again.run, welcome.run, "it is the same host");
    second.kill().unwrap();
    second.wait().unwrap();

    assert!(
        machine
            .says("status")
            .starts_with("running, no chat is working")
    );
    assert_eq!(mode(&machine.folder()), 0o700);
    assert_eq!(mode(&machine.folder().join("host.sock")), 0o600);
    assert_eq!(mode(&machine.folder().join("tools.sock")), 0o600);

    assert_eq!(machine.says("stop"), "stopped\n");
    assert_eq!(machine.says("status"), "not running\n");
    assert_eq!(machine.says("stop"), "not running\n");
}

#[test]
fn two_connections_at_once_start_one_host() {
    let machine = Machine::new();
    let runs: Vec<String> = thread::scope(|scope| {
        let attaching: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let (mut child, welcome) = attach(&machine);
                    child.kill().unwrap();
                    child.wait().unwrap();
                    welcome.run
                })
            })
            .collect();
        attaching
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect()
    });
    assert!(runs.iter().all(|run| *run == runs[0]), "{runs:?}");
}

#[test]
fn a_host_that_cannot_start_says_why() {
    let machine = Machine::new();
    fs::write(machine.folder().join("settings.json"), "{ not json").unwrap();
    let output = machine.run("attach");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("settings.json"), "{error}");
}
