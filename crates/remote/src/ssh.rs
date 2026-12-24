use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use polar_core::GitRoute;

use crate::link::{Connector, Trouble, Wire};
use crate::wire::MARKER;

pub const HOST_PROGRAM: &str = "~/.local/bin/polar-code-host";

pub(crate) const SSH: &str = "/usr/bin/ssh";
const OPTIONS: [&str; 6] = [
    "BatchMode=yes",
    "ConnectTimeout=10",
    "ServerAliveInterval=10",
    "ServerAliveCountMax=3",
    "ClearAllForwardings=yes",
    "LogLevel=ERROR",
];
const NOT_FOUND: i32 = 127;
const LAST_WORDS_TAKE: Duration = Duration::from_millis(500);
const MOST_COMPLAINTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ssh {
    host: String,
    config: Option<PathBuf>,
}

impl Ssh {
    pub fn new(host: impl Into<String>) -> Result<Self> {
        let host = host.into().trim().to_owned();
        if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
            bail!("\"{host}\" is not the name of a machine for ssh");
        }
        Ok(Self { host, config: None })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn with_config(self, file: PathBuf) -> Self {
        Self {
            config: Some(file),
            ..self
        }
    }

    pub(crate) fn options(&self) -> Vec<String> {
        let config = self.config.iter();
        let config = config.flat_map(|file| ["-F".to_owned(), file.display().to_string()]);
        let options = OPTIONS
            .iter()
            .flat_map(|option| ["-o".to_owned(), (*option).to_owned()]);
        config.chain(options).collect()
    }

    fn args(&self) -> Vec<String> {
        let mut args = vec!["-T".to_owned()];
        args.extend(self.options());
        args.extend([
            "--".into(),
            self.host.clone(),
            format!("exec {HOST_PROGRAM} attach"),
        ]);
        args
    }

    pub fn git_route(&self) -> GitRoute {
        let (login, place) = match self.host.rsplit_once('@') {
            Some((login, place)) => (format!("{login}@"), place),
            None => (String::new(), self.host.as_str()),
        };
        let place = match place.contains(':') && !place.starts_with('[') {
            true => format!("[{place}]"),
            false => place.to_owned(),
        };
        let options = self.options();
        let options = options.iter().map(|option| quoted(option));
        let command: Vec<String> = [SSH.to_owned()].into_iter().chain(options).collect();
        GitRoute {
            prefix: format!("{login}{place}:"),
            ssh_command: Some(command.join(" ")),
        }
    }

    pub fn shell(&self, folder: &str) -> Vec<String> {
        vec![
            SSH.into(),
            "-t".into(),
            "-o".into(),
            "ConnectTimeout=10".into(),
            "-o".into(),
            "ClearAllForwardings=yes".into(),
            "--".into(),
            self.host.clone(),
            format!("cd {} && exec \"$SHELL\" -l", quoted(folder)),
        ]
    }
}

pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

impl Connector for Ssh {
    fn connect(&self) -> Result<Wire> {
        let mut child = Command::new(SSH)
            .args(self.args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("ssh could not be started")?;
        let reader = child.stdout.take().context("ssh has no output")?;
        let writer = child.stdin.take().context("ssh has no input")?;
        let errors = child.stderr.take().context("ssh has no error output")?;
        let complaints = Arc::new(Mutex::new(Vec::new()));
        let heard = complaints.clone();
        thread::spawn(move || {
            for line in BufReader::new(errors).lines().map_while(Result::ok) {
                let mut last = heard.lock().unwrap_or_else(PoisonError::into_inner);
                if !line.trim().is_empty() {
                    last.push(line.trim().to_owned());
                }
                if last.len() > MOST_COMPLAINTS {
                    last.remove(0);
                }
            }
        });
        let host = self.host.clone();
        Ok(Wire {
            reader: Box::new(BufReader::new(reader)),
            writer: Box::new(writer),
            starts_after: Some(MARKER),
            hang_up: Box::new(move || {
                let status = ended(&mut child);
                child.kill().ok();
                child.wait().ok();
                let complaints = complaints.lock().unwrap_or_else(PoisonError::into_inner);
                explained(&host, status, &complaints)
            }),
        })
    }
}

fn ended(child: &mut Child) -> Option<ExitStatus> {
    let until = Instant::now() + LAST_WORDS_TAKE;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(10)),
            Ok(status) => return status,
            Err(_) => return None,
        }
    }
}

pub(crate) enum KeyProblem {
    Unknown,
    Changed,
}

pub(crate) fn key_problem(complaints: &[String]) -> Option<KeyProblem> {
    let said = |words: &str| complaints.iter().any(|line| line.contains(words));
    if !said("Host key verification failed") {
        return None;
    }
    let is_changed = said("HAS CHANGED") || said("has changed") || said("REVOKED");
    Some(match is_changed {
        true => KeyProblem::Changed,
        false => KeyProblem::Unknown,
    })
}

pub(crate) fn refused(host: &str, complaints: &[String]) -> Option<String> {
    match key_problem(complaints) {
        Some(KeyProblem::Changed) => Some(format!(
            "The key of {host} is not the one this Mac knows. Somebody may be in between, or the \
             machine was set up anew. Check it, then run ssh {host} in a terminal, which says how \
             to go on."
        )),
        Some(KeyProblem::Unknown) => Some(format!(
            "This Mac does not know {host} yet. Run ssh {host} once in a terminal and accept its key."
        )),
        None if complaints
            .iter()
            .any(|line| line.contains("Permission denied")) =>
        {
            Some(format!(
                "{host} did not accept this Mac's SSH key. ssh {host} has to work without a password."
            ))
        }
        None => complaints.last().cloned(),
    }
}

fn explained(host: &str, status: Option<ExitStatus>, complaints: &[String]) -> Option<Trouble> {
    if status.and_then(|status| status.code()) == Some(NOT_FOUND) {
        return Some(Trouble {
            problem: format!("Polar Code is not installed on {host} yet."),
            wants_install: true,
        });
    }
    refused(host, complaints).map(Trouble::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_of_a_machine_reaches_ssh() {
        for refused in ["", " ", "-oProxyCommand=x", "a b"] {
            assert!(Ssh::new(refused).is_err(), "{refused:?}");
        }
        assert_eq!(Ssh::new(" me@pc ").unwrap().host(), "me@pc");
    }

    #[test]
    fn a_folder_with_a_quote_stays_one_word_in_the_shell() {
        let shell = Ssh::new("pc").unwrap().shell("/home/me/it's here");
        assert_eq!(
            shell.last().unwrap(),
            r#"cd '/home/me/it'\''s here' && exec "$SHELL" -l"#
        );
    }

    #[test]
    fn common_failures_say_what_to_do() {
        let complaints = |line: &str| vec![line.to_owned()];
        let about = |line: &str| explained("pc", None, &complaints(line)).unwrap().problem;
        assert!(about("Host key verification failed.").contains("accept its key"));
        assert!(about("me@pc: Permission denied (publickey).").contains("SSH key"));
        assert_eq!(
            about("ssh: Could not resolve hostname pc"),
            "ssh: Could not resolve hostname pc"
        );
        assert_eq!(explained("pc", None, &[]), None);
    }

    #[test]
    fn a_key_that_changed_is_never_called_a_new_one() {
        let complaints = [
            "Offending ED25519 key in /Users/me/.ssh/known_hosts:3",
            "Host key for pc has changed and you have requested strict checking.",
            "Host key verification failed.",
        ]
        .map(str::to_owned);
        assert!(matches!(
            key_problem(&complaints),
            Some(KeyProblem::Changed)
        ));
        let said = refused("pc", &complaints).unwrap();
        assert!(!said.contains("accept"), "{said}");
    }

    #[test]
    fn git_reaches_a_machine_by_the_same_name_and_options() {
        let route = |host: &str| Ssh::new(host).unwrap().git_route();
        assert_eq!(route("me@pc").prefix, "me@pc:");
        assert_eq!(route("me@fd7a::1").prefix, "me@[fd7a::1]:");
        assert_eq!(route("fd7a::1").prefix, "[fd7a::1]:");
        let command = route("pc").ssh_command.unwrap();
        assert!(
            command.starts_with("/usr/bin/ssh '-o' 'BatchMode=yes'"),
            "{command}"
        );
    }
}
