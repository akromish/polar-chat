use std::io::{BufRead, BufReader};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use crate::link::{Connector, Wire};
use crate::wire::MARKER;

pub const HOST_PROGRAM: &str = "~/.local/bin/polar-code-host";

const SSH: &str = "/usr/bin/ssh";
const NOT_FOUND: i32 = 127;
const LAST_WORDS_TAKE: Duration = Duration::from_millis(500);
const MOST_COMPLAINTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ssh {
    host: String,
}

impl Ssh {
    pub fn new(host: impl Into<String>) -> Result<Self> {
        let host = host.into().trim().to_owned();
        if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
            bail!("\"{host}\" is not the name of a machine for ssh");
        }
        Ok(Self { host })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn args(&self) -> Vec<String> {
        let options = [
            "BatchMode=yes",
            "ConnectTimeout=10",
            "ServerAliveInterval=10",
            "ServerAliveCountMax=3",
            "ClearAllForwardings=yes",
            "LogLevel=ERROR",
        ];
        let mut args = vec!["-T".to_owned()];
        args.extend(
            options
                .iter()
                .flat_map(|option| ["-o".into(), (*option).into()]),
        );
        args.extend([
            "--".into(),
            self.host.clone(),
            format!("exec {HOST_PROGRAM} attach"),
        ]);
        args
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

fn explained(host: &str, status: Option<ExitStatus>, complaints: &[String]) -> Option<String> {
    let said = |words: &str| complaints.iter().any(|line| line.contains(words));
    if status.and_then(|status| status.code()) == Some(NOT_FOUND) {
        return Some(format!(
            "Polar Code is not installed on {host} yet. Run scripts/install-host.sh {host} in Polar Code's repository."
        ));
    }
    if said("Host key verification failed") {
        return Some(format!(
            "This Mac does not know {host} yet. Run ssh {host} once in a terminal and accept its key."
        ));
    }
    if said("Permission denied") {
        return Some(format!(
            "{host} did not accept this Mac's SSH key. ssh {host} has to work without a password."
        ));
    }
    complaints.last().cloned()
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
        let about = |line: &str| explained("pc", None, &complaints(line)).unwrap();
        assert!(about("Host key verification failed.").contains("ssh pc"));
        assert!(about("me@pc: Permission denied (publickey).").contains("SSH key"));
        assert_eq!(
            about("ssh: Could not resolve hostname pc"),
            "ssh: Could not resolve hostname pc"
        );
        assert_eq!(explained("pc", None, &[]), None);
    }
}
