use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use polar_core::{Load, Settings, ThreadStore, paths};
use polar_engine::AppTools;
use rustix::fs::{FlockOperation, flock};

use crate::harnesses::installed_harnesses;
use crate::host::{Host, HostOptions};
use crate::ssh::quoted;
use crate::wire::{BUILD, HostStatus, MARKER, ToApp, ToHost, read_frame, write_frame};

pub const DAEMON: &str = "daemon";
pub const ENVIRONMENT: &str = "environment";

const STARTS_WITHIN: Duration = Duration::from_secs(20);
const STOPS_WITHIN: Duration = Duration::from_secs(10);
const SHELL_ANSWERS_WITHIN: Duration = Duration::from_secs(8);
const LOOK_AGAIN: Duration = Duration::from_millis(40);
const OF_THIS_CONNECTION_ONLY: [&str; 4] =
    ["SSH_AUTH_SOCK", "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"];
const OF_THE_SHELL_ONLY: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

pub struct Place {
    folder: PathBuf,
}

impl Place {
    pub fn usual() -> Result<Self> {
        Self::at(paths::host_dir()?)
    }

    pub fn at(folder: PathBuf) -> Result<Self> {
        fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
        fs::set_permissions(&folder, Permissions::from_mode(0o700))?;
        Ok(Self { folder })
    }

    fn socket(&self) -> PathBuf {
        self.folder.join("host.sock")
    }

    fn log(&self) -> PathBuf {
        self.folder.join("host.log")
    }

    fn connect(&self) -> io::Result<UnixStream> {
        UnixStream::connect(self.socket())
    }

    fn request(&self, frame: &ToHost) -> Result<ToApp> {
        let mut stream = self.connect()?;
        stream.set_read_timeout(Some(STOPS_WITHIN))?;
        write_frame(&mut stream, frame)?;
        read_frame(&mut BufReader::new(stream))?.context("the host closed the connection")
    }

    pub fn status(&self) -> Option<HostStatus> {
        match self.request(&ToHost::Status) {
            Ok(ToApp::Status(status)) => Some(status),
            _ => None,
        }
    }

    pub fn stop(&self, only_if_idle: bool) -> Result<bool> {
        let retires = matches!(
            self.request(&ToHost::Retire { only_if_idle })?,
            ToApp::Retiring(true)
        );
        if !retires {
            return Ok(false);
        }
        let until = Instant::now() + STOPS_WITHIN;
        while self.connect().is_ok() {
            if Instant::now() > until {
                bail!("the host did not stop");
            }
            thread::sleep(LOOK_AGAIN);
        }
        Ok(true)
    }

    fn start(&self, program: &Path) -> Result<()> {
        let log = File::create(self.log())?;
        let mut command = Command::new(program);
        command
            .arg(DAEMON)
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        if let Some(variables) = login_environment(program) {
            command.env_clear().envs(variables);
        }
        if let Some(folder) = std::env::var_os(paths::DATA_DIR_ENV) {
            command.env(paths::DATA_DIR_ENV, folder);
        }
        for name in OF_THE_SHELL_ONLY {
            command.env_remove(name);
        }
        let mut daemon = command.spawn().context("starting the host")?;
        let until = Instant::now() + STARTS_WITHIN;
        while self.connect().is_err() {
            let has_ended = daemon.try_wait()?.is_some_and(|status| !status.success());
            if has_ended || Instant::now() > until {
                let log = fs::read_to_string(self.log()).unwrap_or_default();
                bail!("the host did not start. {}", log.trim());
            }
            thread::sleep(LOOK_AGAIN);
        }
        Ok(())
    }

    fn make_current(&self, program: &Path) -> Result<()> {
        match self.status() {
            Some(status) if status.build == BUILD => Ok(()),
            Some(_) => match self.stop(true)? {
                true => self.start(program),
                false => Ok(()),
            },
            None => self.start(program),
        }
    }

    pub fn attach(&self) -> Result<()> {
        self.make_current(&std::env::current_exe()?)?;
        let stream = self.connect().context("reaching the host")?;
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{MARKER}")?;
        stdout.flush()?;
        let mut to_host = stream.try_clone()?;
        thread::spawn(move || {
            io::copy(&mut io::stdin().lock(), &mut to_host).ok();
            to_host.shutdown(Shutdown::Both).ok();
        });
        pass_on(stream, stdout)
    }

    pub fn run_daemon(&self) -> Result<()> {
        rustix::process::setsid().ok();
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.folder.join("host.lock"))?;
        if flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
            return Ok(());
        }
        let socket = self.socket();
        fs::remove_file(&socket).ok();
        let program = std::env::current_exe()?;
        let settings_file = paths::settings_file(&self.folder);
        Settings::load(&settings_file)?;
        let (host, running) = Host::start(HostOptions {
            store: ThreadStore::open(&self.folder)?,
            discover: Box::new(move || {
                let settings = Settings::load(&settings_file).unwrap_or_else(|error| {
                    eprintln!("Using default settings: {error:#}");
                    Settings::default()
                });
                installed_harnesses(&settings)
            }),
            tools: Some(AppTools::start_at(self.folder.join("tools.sock"), program)?),
            home: paths::expand_home("~".as_ref()),
            load: Arc::new(Load::read),
        })?;
        let listener = UnixListener::bind(&socket)
            .with_context(|| format!("listening on {}", socket.display()))?;
        fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Err(error) = host.serve(stream) {
                    eprintln!("A connection was refused: {error:#}");
                }
            }
        });
        running.join().ok();
        fs::remove_file(&socket).ok();
        Ok(())
    }
}

fn pass_on(mut from: impl Read, mut to: impl Write) -> Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buffer)? {
            0 => return Ok(()),
            size => {
                to.write_all(&buffer[..size])?;
                to.flush()?;
            }
        }
    }
}

pub fn print_environment() -> Result<()> {
    let variables: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "\n{MARKER}")?;
    writeln!(stdout, "{}", serde_json::to_string(&variables)?)?;
    Ok(())
}

fn login_environment(program: &Path) -> Option<BTreeMap<String, String>> {
    let shell = std::env::var_os("SHELL")?;
    let mut command = Command::new(shell);
    command
        .arg("-ilc")
        .arg(format!(
            "{} {ENVIRONMENT}",
            quoted(&program.display().to_string())
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in OF_THIS_CONNECTION_ONLY {
        command.env_remove(name);
    }
    let mut child = command.spawn().ok()?;
    let mut output = child.stdout.take()?;
    let (sender, printed) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        output.read_to_end(&mut text).ok();
        sender.send(text).ok();
    });
    let printed = printed.recv_timeout(SHELL_ANSWERS_WITHIN);
    child.kill().ok();
    child.wait().ok();
    variables_in(&String::from_utf8_lossy(&printed.ok()?))
}

fn variables_in(printed: &str) -> Option<BTreeMap<String, String>> {
    let mut lines = printed.lines();
    lines.find(|line| *line == MARKER)?;
    serde_json::from_str(lines.next()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_is_found_after_what_a_startup_file_prints() {
        let printed = format!("Welcome!\n\n{MARKER}\n{{\"PATH\":\"/a:/b\"}}\nbye\n");
        assert_eq!(variables_in(&printed).unwrap()["PATH"], "/a:/b");
        assert_eq!(variables_in("Welcome!\n"), None);
    }
}
