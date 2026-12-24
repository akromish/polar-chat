use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use polar_core::{GitRoute, paths};

use crate::ssh::{KeyProblem, SSH, Ssh, key_problem, quoted, refused};
use crate::ssh_config::{self, KnownHost};
use crate::wire::{BUILD, MARKER, PROTOCOL};

const KEYGEN: &str = "/usr/bin/ssh-keygen";
const PROGRAM: &str = "polar-code-host";
const LOOKING_TAKES: Duration = Duration::from_secs(40);
const INSTALLING_TAKES: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKey {
    pub kind: String,
    pub fingerprint: String,
    pub lines: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub system: String,
    pub build: Option<String>,
    pub has_git: bool,
}

impl Found {
    pub fn is_current(&self) -> bool {
        self.build.as_deref() == Some(BUILD)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    UnknownKey(HostKey),
    Found(Found),
}

pub trait SetUp: Send + Sync {
    fn known_hosts(&self) -> Vec<KnownHost>;
    fn route(&self, ssh: &Ssh) -> GitRoute;
    fn look(&self, ssh: &Ssh) -> Result<Look>;
    fn trust(&self, ssh: &Ssh, key: &HostKey) -> Result<()>;
    fn install(&self, ssh: &Ssh, on: &Found) -> Result<()>;
}

#[derive(Debug, Clone, Default)]
pub struct Programs {
    folders: Vec<PathBuf>,
}

impl Programs {
    pub fn beside(program: &Path) -> Self {
        let folder = program.parent().unwrap_or(Path::new("/"));
        Self {
            folders: vec![folder.join("../Resources/hosts"), folder.join("../hosts")],
        }
    }

    pub fn within(folder: PathBuf) -> Self {
        Self {
            folders: vec![folder],
        }
    }

    fn for_system(&self, system: &str) -> Option<PathBuf> {
        let triple = triple_of(system)?;
        let mut places = self
            .folders
            .iter()
            .map(|folder| folder.join(triple).join(PROGRAM));
        places.find(|place| place.is_file())
    }
}

fn triple_of(system: &str) -> Option<&'static str> {
    Some(match system {
        "Linux x86_64" => "x86_64-unknown-linux-musl",
        "Linux aarch64" | "Linux arm64" => "aarch64-unknown-linux-musl",
        "Darwin arm64" => "aarch64-apple-darwin",
        "Darwin x86_64" => "x86_64-apple-darwin",
        _ => return None,
    })
}

pub struct OverSsh {
    pub programs: Programs,
}

struct Said {
    status: Option<ExitStatus>,
    output: String,
    complaints: Vec<String>,
}

impl Said {
    fn is_success(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }

    fn after_marker(&self) -> Option<Vec<&str>> {
        let mut lines = self.output.lines().map(str::trim_end);
        lines.find(|line| *line == MARKER)?;
        Some(lines.collect())
    }

    fn problem(&self, host: &str) -> anyhow::Error {
        let said = refused(host, &self.complaints);
        anyhow!(said.unwrap_or_else(|| match self.status {
            Some(_) => format!("{host} did not answer as expected."),
            None => format!("{host} did not answer in time."),
        }))
    }
}

fn finished(child: &mut Child, time: Duration) -> Option<ExitStatus> {
    let until = Instant::now() + time;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < until => thread::sleep(POLL),
            _ => {
                child.kill().ok();
                child.wait().ok();
                return None;
            }
        }
    }
}

fn listened(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut heard = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut heard).ok();
        }
        heard
    })
}

fn run(mut command: Command, input: Vec<u8>, time: Duration) -> Result<Said> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("ssh could not be started")?;
    let stdin = child.stdin.take();
    let writing = thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            stdin.write_all(&input).ok();
        }
    });
    let output = listened(child.stdout.take());
    let errors = listened(child.stderr.take());
    let status = finished(&mut child, time);
    if status.is_none() {
        return Ok(Said {
            status,
            output: String::new(),
            complaints: Vec::new(),
        });
    }
    writing.join().ok();
    let text = |heard: thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&heard.join().unwrap_or_default()).into_owned()
    };
    Ok(Said {
        status,
        output: text(output),
        complaints: text(errors)
            .lines()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect(),
    })
}

fn over(ssh: &Ssh, more: &[String], script: &str) -> Command {
    let mut command = Command::new(SSH);
    command
        .arg("-T")
        .args(more)
        .args(ssh.options())
        .arg("--")
        .arg(ssh.host())
        .arg(format!("exec sh -c {}", quoted(script)));
    command
}

fn looking() -> String {
    format!(
        "echo {marker}; uname -sm; \
         \"$HOME/.local/bin/{PROGRAM}\" version 2>/dev/null || echo none; \
         command -v git >/dev/null 2>&1 && echo git || echo none",
        marker = quoted(MARKER)
    )
}

fn installing(size: usize) -> String {
    format!(
        "set -eu\n\
         folder=\"$HOME/.local/bin\"\n\
         mkdir -p \"$folder\"\n\
         new=\"$folder/.{PROGRAM}.$$\"\n\
         trap 'rm -f \"$new\"' EXIT\n\
         cat > \"$new\"\n\
         if [ \"$(wc -c < \"$new\" | tr -d ' ')\" != {size} ]; then\n\
         echo 'Only a part of the program arrived.' >&2; exit 1\n\
         fi\n\
         chmod 755 \"$new\"\n\
         version=\"$(\"$new\" version)\"\n\
         if [ \"$version\" != {wanted} ]; then\n\
         echo 'The program in this app is not of its own version.' >&2; exit 1\n\
         fi\n\
         mv -f \"$new\" \"$folder/{PROGRAM}\"\n\
         echo {marker}",
        wanted = quoted(&format!("build {BUILD}, protocol {PROTOCOL}")),
        marker = quoted(MARKER)
    )
}

fn found_in(lines: &[&str]) -> Option<Found> {
    let [system, version, git] = lines else {
        return None;
    };
    let build = version.strip_prefix("build ").and_then(|rest| {
        let (build, _) = rest.split_once(',')?;
        Some(build.to_owned())
    });
    Some(Found {
        system: (*system).to_owned(),
        build,
        has_git: *git == "git",
    })
}

fn key_in(printed: &str) -> Option<(String, String)> {
    let mut words = printed.lines().next()?.split_whitespace();
    let fingerprint = words.nth(1)?.to_owned();
    let kind = words.last()?.trim_matches(['(', ')']).to_owned();
    Some((kind, fingerprint))
}

fn key_of(ssh: &Ssh) -> Result<Option<HostKey>> {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("known");
    let options: Vec<String> = [
        format!("UserKnownHostsFile={}", file.display()),
        "StrictHostKeyChecking=accept-new".to_owned(),
        "PreferredAuthentications=none".to_owned(),
        "ControlPath=none".to_owned(),
    ]
    .into_iter()
    .flat_map(|option| ["-o".to_owned(), option])
    .collect();
    run(over(ssh, &options, "true"), Vec::new(), LOOKING_TAKES)?;
    let Ok(lines) = fs::read_to_string(&file) else {
        return Ok(None);
    };
    let printed = Command::new(KEYGEN).arg("-lf").arg(&file).output()?;
    let shown = key_in(&String::from_utf8_lossy(&printed.stdout));
    Ok(shown.map(|(kind, fingerprint)| HostKey {
        kind,
        fingerprint,
        lines,
    }))
}

fn known_hosts_file(ssh: &Ssh) -> Result<PathBuf> {
    let output = Command::new(SSH)
        .arg("-G")
        .args(ssh.options())
        .args(["--", ssh.host()])
        .stdin(Stdio::null())
        .output()?;
    let said = String::from_utf8_lossy(&output.stdout);
    let file = said
        .lines()
        .find_map(|line| line.strip_prefix("userknownhostsfile "))
        .and_then(|files| files.split_whitespace().next())
        .unwrap_or("~/.ssh/known_hosts");
    if matches!(file, "none" | "/dev/null") {
        bail!(
            "Your ssh settings keep no list of known machines for {}.",
            ssh.host()
        );
    }
    Ok(paths::expand_home(Path::new(file)))
}

fn remember(file: &Path, lines: &str) -> Result<()> {
    if let Some(folder) = file.parent().filter(|folder| !folder.is_dir()) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let before = fs::read(file).unwrap_or_default();
    let starts = match before.last() {
        Some(last) if *last != b'\n' => "\n",
        _ => "",
    };
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut opened| opened.write_all(format!("{starts}{lines}").as_bytes()))
        .with_context(|| format!("writing {}", file.display()))
}

impl SetUp for OverSsh {
    fn known_hosts(&self) -> Vec<KnownHost> {
        ssh_config::known_hosts()
    }

    fn route(&self, ssh: &Ssh) -> GitRoute {
        ssh.git_route()
    }

    fn look(&self, ssh: &Ssh) -> Result<Look> {
        let said = run(over(ssh, &[], &looking()), Vec::new(), LOOKING_TAKES)?;
        if let Some(found) = said.after_marker().and_then(|lines| found_in(&lines)) {
            return Ok(Look::Found(found));
        }
        if let Some(KeyProblem::Unknown) = key_problem(&said.complaints)
            && let Some(key) = key_of(ssh)?
        {
            return Ok(Look::UnknownKey(key));
        }
        Err(said.problem(ssh.host()))
    }

    fn trust(&self, ssh: &Ssh, key: &HostKey) -> Result<()> {
        remember(&known_hosts_file(ssh)?, &key.lines)
    }

    fn install(&self, ssh: &Ssh, on: &Found) -> Result<()> {
        let (host, system) = (ssh.host(), &on.system);
        if triple_of(system).is_none() {
            bail!("Polar Code does not run on {system}.");
        }
        let program = self.programs.for_system(system).with_context(|| {
            format!(
                "This copy of Polar Code does not carry its program for {system}. Run \
                 scripts/install-host.sh {host} in Polar Code's repository."
            )
        })?;
        let bytes = fs::read(&program).with_context(|| program.display().to_string())?;
        let script = installing(bytes.len());
        let said = run(over(ssh, &[], &script), bytes, INSTALLING_TAKES)?;
        if said.is_success() && said.after_marker().is_some() {
            return Ok(());
        }
        Err(said.problem(host)).with_context(|| format!("Could not install it on {host}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_machine_says_is_read_after_what_its_shell_prints() {
        let said = Said {
            status: None,
            output: format!("Welcome!\r\n{MARKER}\nLinux x86_64\nbuild 01ab, protocol 2\ngit\n"),
            complaints: Vec::new(),
        };
        let found = found_in(&said.after_marker().unwrap()).unwrap();
        assert_eq!(found.system, "Linux x86_64");
        assert_eq!(found.build.as_deref(), Some("01ab"));
        assert!(found.has_git && !found.is_current());
        let bare = found_in(&["Darwin arm64", "none", "none"]).unwrap();
        assert_eq!((bare.build, bare.has_git), (None, false));
        assert_eq!(found_in(&["Linux x86_64"]), None);
    }

    #[test]
    fn a_fingerprint_is_read_from_what_ssh_keygen_prints() {
        let printed = "256 SHA256:abc+/x |1|x=|y= (ED25519)\n3072 SHA256:def pc (RSA)\n";
        let key = ("ED25519".to_owned(), "SHA256:abc+/x".to_owned());
        assert_eq!(key_in(printed), Some(key));
        assert_eq!(key_in(""), None);
    }

    #[test]
    fn an_accepted_key_is_added_on_a_line_of_its_own() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".ssh/known_hosts");
        remember(&file, "pc ssh-ed25519 AAA\n").unwrap();
        fs::write(&file, "old ssh-rsa BBB").unwrap();
        remember(&file, "pc ssh-ed25519 AAA\n").unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "old ssh-rsa BBB\npc ssh-ed25519 AAA\n"
        );
    }

    #[test]
    fn the_program_for_a_machine_is_the_one_for_its_system() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join("aarch64-unknown-linux-musl");
        fs::create_dir(&place).unwrap();
        fs::write(place.join(PROGRAM), "").unwrap();
        let programs = Programs::within(folder.path().to_owned());
        assert!(programs.for_system("Linux aarch64").is_some());
        assert!(programs.for_system("Linux x86_64").is_none());
        assert!(programs.for_system("FreeBSD amd64").is_none());
    }
}
