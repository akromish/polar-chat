use std::fs;
use std::future::Future;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use polar_core::paths::DATA_DIR_ENV;
use polar_core::{Cancel, Luggage, ThreadId};
use polar_remote::{
    Bring, Found, Greeting, Link, LinkEvent, Look, Naming, OverSsh, PROTOCOL, Programs, SetUp, Ssh,
    Standing, bring_back, take_along,
};

const PROGRAM: &str = env!("CARGO_BIN_EXE_polar-code-host");
const SSHD: &str = "/usr/sbin/sshd";
const PATIENCE: Duration = Duration::from_secs(20);
const NO_REAL_HARNESS: &str = r#"{ "harness_paths": {
    "claude": "/usr/bin/false", "codex": "/usr/bin/false", "opencode": "/usr/bin/false"
} }"#;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn wait_for<T>(work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    loop {
        match work.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(result) => return result,
            Poll::Pending => thread::park(),
        }
    }
}

fn run(program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.com")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.com")
        .output()
        .unwrap();
    let complaint = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{program} {args:?}: {complaint}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn git(folder: &Path, args: &[&str]) -> String {
    let folder = folder.display().to_string();
    let mut all = vec!["-C", folder.as_str()];
    all.extend(args);
    run("git", &all)
}

struct FarAway {
    dir: tempfile::TempDir,
    server: Child,
}

impl FarAway {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("polar")
            .tempdir_in("/tmp")
            .unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        for key in ["machine", "me"] {
            run(
                "ssh-keygen",
                &["-q", "-t", "ed25519", "-N", "", "-f", &at(key)],
            );
        }
        let home = at("home");
        fs::create_dir_all(format!("{home}/data/host")).unwrap();
        fs::write(format!("{home}/data/host/settings.json"), NO_REAL_HARNESS).unwrap();
        let shell = format!(
            "#!/bin/sh\nexec env -i HOME='{home}' {DATA_DIR_ENV}='{home}/data' SHELL=/bin/sh \
             PATH=/usr/bin:/bin /bin/sh -c \"$SSH_ORIGINAL_COMMAND\"\n"
        );
        fs::write(at("shell"), shell).unwrap();
        fs::set_permissions(at("shell"), fs::Permissions::from_mode(0o755)).unwrap();
        let port = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = port.local_addr().unwrap().port();
        let settings = format!(
            "ListenAddress 127.0.0.1:{port}\nHostKey {}\nAuthorizedKeysFile {}\nPidFile none\n\
             StrictModes no\nUsePAM no\nPasswordAuthentication no\n\
             KbdInteractiveAuthentication no\nForceCommand {}\n",
            at("machine"),
            at("me.pub"),
            at("shell")
        );
        fs::write(at("sshd_config"), settings).unwrap();
        let user = run("id", &["-un"]);
        let config = format!(
            "Host far\n  HostName 127.0.0.1\n  Port {port}\n  User {user}\n  IdentityFile {}\n  \
             IdentitiesOnly yes\n  IdentityAgent none\n  UserKnownHostsFile {}\n  \
             GlobalKnownHostsFile /dev/null\n",
            at("me"),
            at("known_hosts")
        );
        fs::write(at("ssh_config"), config).unwrap();
        let server = Command::new(SSHD)
            .args(["-D", "-e", "-f", &at("sshd_config")])
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + PATIENCE;
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < until, "sshd did not start");
            thread::sleep(Duration::from_millis(20));
        }
        Self { dir, server }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn ssh(&self) -> Ssh {
        let config = self.dir.path().join("ssh_config");
        Ssh::new("far").unwrap().with_config(config)
    }

    fn over_ssh(&self) -> OverSsh {
        let folder = self.dir.path().join("hosts");
        for triple in ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]
            .into_iter()
            .chain(["aarch64-apple-darwin", "x86_64-apple-darwin"])
        {
            fs::create_dir_all(folder.join(triple)).unwrap();
            fs::copy(PROGRAM, folder.join(triple).join("polar-code-host")).unwrap();
        }
        OverSsh {
            programs: Programs::within(folder),
        }
    }
}

impl Drop for FarAway {
    fn drop(&mut self) {
        Command::new(PROGRAM)
            .arg("stop")
            .env("HOME", self.home())
            .env(DATA_DIR_ENV, self.home().join("data"))
            .output()
            .ok();
        self.server.kill().ok();
        self.server.wait().ok();
    }
}

fn found(look: Look) -> Found {
    match look {
        Look::Found(found) => found,
        Look::UnknownKey(_) => panic!("the key is known by now"),
    }
}

#[test]
#[ignore = "starts an SSH server of its own"]
fn a_new_machine_is_set_up_gets_a_repo_and_gives_the_work_back() {
    let far = FarAway::new();
    let (ssh, setup) = (far.ssh(), far.over_ssh());

    let Look::UnknownKey(key) = setup.look(&ssh).unwrap() else {
        panic!("nobody has accepted this key");
    };
    let printed = run(
        "ssh-keygen",
        &[
            "-lf",
            &far.dir.path().join("machine.pub").display().to_string(),
        ],
    );
    assert!(printed.contains(&key.fingerprint), "{printed} {key:?}");
    assert_eq!(key.kind, "ED25519");
    assert!(!far.dir.path().join("known_hosts").exists());
    setup.trust(&ssh, &key).unwrap();

    let bare = found(setup.look(&ssh).unwrap());
    assert!(bare.build.is_none() && bare.has_git, "{bare:?}");
    setup.install(&ssh, &bare).unwrap();
    assert!(found(setup.look(&ssh).unwrap()).is_current());

    let greeting = Greeting {
        protocol: PROTOCOL,
        client: ThreadId::generate().to_string(),
        folder: "~/git".into(),
        naming: Naming::default(),
    };
    let (link, events) = Link::open(ssh.clone(), greeting);
    let until = Instant::now() + PATIENCE;
    loop {
        match events.try_recv() {
            Ok(LinkEvent::Standing(Standing::Online)) => break,
            Ok(LinkEvent::Standing(Standing::Offline { trouble, .. })) => panic!("{trouble:?}"),
            _ => thread::sleep(Duration::from_millis(5)),
        }
        assert!(Instant::now() < until, "the host did not answer");
    }

    let mine = far.dir.path().join("mine");
    let repo = mine.join("radio");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    fs::write(repo.join("one"), "1").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "one"]);
    fs::write(repo.join("two"), "not committed").unwrap();

    let (route, base) = (ssh.git_route(), far.home().join("git"));
    let bring = |with_changes| Bring {
        luggage: Luggage::of(&repo).unwrap(),
        with_changes,
        with_files: true,
    };
    let send = |chat: &ThreadId, bring: &Bring| {
        wait_for(take_along(
            &link,
            &route,
            &base,
            chat,
            bring,
            &Cancel::default(),
        ))
        .unwrap()
    };
    let first = send(&ThreadId::generate(), &bring(true));
    assert_eq!((first.repo.as_str(), first.carried), ("radio", None));
    let there = base.join("radio");
    let changed = fs::read_to_string(there.join("two")).unwrap();
    assert_eq!(changed, "not committed");
    assert_eq!(git(&there, &["branch", "--show-current"]), "main");

    git(&repo, &["add", "."]);
    git(&repo, &["commit", "--quiet", "-m", "two"]);
    let second = send(&ThreadId::generate(), &bring(false));
    assert_eq!(second.repo, "radio");
    let carried = second.carried.unwrap();
    assert_eq!(carried.commit, git(&repo, &["rev-parse", "HEAD"]));
    assert_eq!(git(&there, &["cat-file", "-t", &carried.commit]), "commit");
    assert_eq!(git(&there, &["log", "--format=%s"]), "one");

    let mac_side = |args: &[&str]| git(&repo, args);
    let route_back = ssh.git_route();
    fs::write(there.join("three"), "3").unwrap();
    git(&there, &["add", "three"]);
    git(&there, &["commit", "--quiet", "-m", "three"]);
    let chat = ThreadId::generate();
    let missing = wait_for(bring_back(&link, &route_back, "far", &chat, mine.clone()));
    assert!(missing.unwrap_err().to_string().contains("deleted"));
    let outgoing = polar_core::carry::outgoing(&there).unwrap();
    let brought = polar_core::carry::bring_back(
        &mine,
        &outgoing,
        "far",
        &chat,
        &route_back,
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(brought.branch, "far/main");
    assert_eq!(mac_side(&["log", "-1", "--format=%s", "far/main"]), "three");
    assert_eq!(mac_side(&["log", "-1", "--format=%s", "main"]), "two");
    link.close();
}

#[test]
#[ignore = "starts an SSH server of its own"]
fn a_machine_whose_key_changed_is_refused_and_its_key_is_not_offered() {
    let far = FarAway::new();
    let (ssh, setup) = (far.ssh(), far.over_ssh());
    let Look::UnknownKey(mut key) = setup.look(&ssh).unwrap() else {
        panic!("nobody has accepted this key");
    };
    let other = fs::read_to_string(far.dir.path().join("me.pub")).unwrap();
    let other: Vec<&str> = other.split_whitespace().take(2).collect();
    let place = key.lines.split_whitespace().next().unwrap().to_owned();
    key.lines = format!("{place} {}\n", other.join(" "));
    setup.trust(&ssh, &key).unwrap();
    let said = setup.look(&ssh).unwrap_err().to_string();
    assert!(said.contains("not the one this Mac knows"), "{said}");
}
