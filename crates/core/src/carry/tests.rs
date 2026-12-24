use std::process::Command;

use tempfile::TempDir;

use super::*;
use crate::worktree::{Source, create};

struct Machines {
    _folder: TempDir,
    here: PathBuf,
    there: PathBuf,
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.com")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.com")
        .output()
        .unwrap();
    let complaint = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {complaint}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn write(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(folder: &Path, name: &str) -> String {
    fs::read_to_string(folder.join(name)).unwrap()
}

fn commit(folder: &Path, name: &str, text: &str) -> String {
    write(folder, name, text);
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", "Change"]);
    git(folder, &["rev-parse", "HEAD"])
}

const ORIGIN: &str = "git@github.com:me/radio.git";

impl Machines {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let machines = Self {
            _folder: folder,
            here: root.join("here"),
            there: root.join("there"),
        };
        let radio = machines.radio();
        fs::create_dir_all(&radio).unwrap();
        fs::create_dir_all(&machines.there).unwrap();
        git(&radio, &["init", "-q", "-b", "main"]);
        git(&radio, &["remote", "add", "origin", ORIGIN]);
        write(&radio, ".gitignore", ".env*\ntarget/\n");
        write(&radio, ".worktreeinclude", ".env\n");
        commit(&radio, "tune.txt", "17 MHz\n");
        machines
    }

    fn radio(&self) -> PathBuf {
        self.here.join("radio")
    }

    fn luggage(&self) -> Luggage {
        Luggage::of(&self.radio()).unwrap()
    }

    fn carry(&self, with_changes: bool, with_files: bool) -> (Carried, String, bool) {
        let luggage = self.luggage();
        let cancel = Cancel::default();
        let id = ThreadId::generate();
        let carried = luggage.carry(id.clone(), with_changes, &cancel).unwrap();
        let room = make_room(&self.there, &luggage.name, &luggage.identity, &id).unwrap();
        luggage
            .send(&carried, &room, &GitRoute::local(), &cancel)
            .unwrap();
        if let Some(repo) = room.repo {
            return (carried, repo, false);
        }
        let files = match with_files {
            true => luggage.pack_files().unwrap(),
            false => Vec::new(),
        };
        let delivery = Delivery {
            carried: carried.clone(),
            name: luggage.name.clone(),
            branch: luggage.branch.clone(),
            origin: luggage.origin.clone(),
            files,
        };
        (carried, unpack(&self.there, &delivery).unwrap(), true)
    }

    fn bring_back(&self, folder: &Path) -> Result<Brought> {
        let outgoing = outgoing(folder).unwrap();
        bring_back(
            &self.here,
            &outgoing,
            "my pc",
            &ThreadId::generate(),
            &GitRoute::local(),
            &Cancel::default(),
        )
    }
}

fn refs_of_ours(folder: &Path) -> String {
    git(folder, &["for-each-ref", "refs/polar-code"])
}

#[test]
fn the_same_repository_is_known_by_any_way_of_writing_its_address() {
    let key = Some("github.com/me/radio".to_owned());
    for url in [
        "git@github.com:me/radio.git",
        "github.com:me/radio",
        "https://github.com/me/radio",
        "https://me:secret@GitHub.com/Me/Radio.git/",
        "ssh://git@github.com:22/me/radio.git",
    ] {
        assert_eq!(origin_key(url), key, "{url}");
    }
    for url in [
        "/srv/radio.git",
        "../radio",
        "file:///srv/radio",
        "",
        "https://x",
    ] {
        assert_eq!(origin_key(url), None, "{url}");
    }
}

#[test]
fn a_password_in_an_address_stays_here() {
    let kept = |url: &str| without_password(url);
    assert_eq!(kept("https://me:token@host/a.git"), "https://host/a.git");
    assert_eq!(kept("https://token@host/a.git"), "https://host/a.git");
    assert_eq!(kept("ssh://git:x@host:22/a"), "ssh://git@host:22/a");
    assert_eq!(kept("https://host/a@b"), "https://host/a@b");
    assert_eq!(kept(ORIGIN), ORIGIN);
}

#[test]
fn a_missing_repository_arrives_whole_with_commits_nobody_has_pushed() {
    let machines = Machines::new();
    let radio = machines.radio();
    git(&radio, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let unpushed = commit(&radio, "tune.txt", "19 MHz\n");
    git(&radio, &["branch", "a-secret-plan"]);
    write(&radio, ".env", "KEY=1");
    write(&radio, ".env.local", "KEY=2");

    let (_, repo, is_new) = machines.carry(false, true);
    assert!(is_new);
    assert_eq!(repo, "radio");
    let there = machines.there.join("radio");
    assert_eq!(git(&there, &["rev-parse", "HEAD"]), unpushed);
    assert_eq!(git(&there, &["branch", "--show-current"]), "main");
    assert_eq!(git(&there, &["status", "--porcelain"]), "");
    assert_eq!(git(&there, &["remote", "get-url", "origin"]), ORIGIN);
    assert_eq!(git(&there, &["rev-list", "--count", "@{upstream}.."]), "1");
    assert_eq!(read(&there, "tune.txt"), "19 MHz\n");
    assert_eq!(read(&there, ".env"), "KEY=1");
    assert!(!there.join(".env.local").exists(), "nobody named it");
    let branches = git(&there, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches, "main", "other branches stay here");
    assert_eq!(refs_of_ours(&there), "");
    assert!(!machines.there.join(".polar-code").exists());
}

#[test]
fn uncommitted_changes_go_along_only_when_asked_and_change_nothing_here() {
    let machines = Machines::new();
    let radio = machines.radio();
    commit(&radio, "old.txt", "old");
    write(&radio, "tune.txt", "21 MHz\n");
    write(&radio, "new file.txt", "new");
    fs::remove_file(radio.join("old.txt")).unwrap();
    git(&radio, &["add", "tune.txt"]);
    write(&radio, ".env", "KEY=1");
    let before = git(&radio, &["status", "--porcelain"]);
    assert_eq!(
        machines.luggage().changed,
        ["old.txt", "tune.txt", "new file.txt"].map(PathBuf::from)
    );

    let (_, repo, _) = machines.carry(true, false);
    let there = machines.there.join(repo);
    assert_eq!(read(&there, "tune.txt"), "21 MHz\n");
    assert_eq!(read(&there, "new file.txt"), "new");
    assert!(!there.join("old.txt").exists());
    assert!(!there.join(".env").exists(), "ignored files are no changes");
    let status = git(&there, &["status", "--porcelain"]);
    assert_eq!(status, "D old.txt\n M tune.txt\n?? \"new file.txt\"");
    assert_eq!(git(&radio, &["status", "--porcelain"]), before);
    assert_eq!(refs_of_ours(&radio), "");

    fs::remove_dir_all(&there).unwrap();
    let (_, repo, _) = machines.carry(false, false);
    let there = machines.there.join(repo);
    assert_eq!(git(&there, &["status", "--porcelain"]), "");
    assert_eq!(read(&there, "tune.txt"), "17 MHz\n");
}

#[test]
fn a_repository_that_is_there_gets_a_worktree_and_its_checkout_is_left_alone() {
    let machines = Machines::new();
    let radio = machines.radio();
    let (_, repo, _) = machines.carry(false, false);
    let there = machines.there.join("wireless");
    fs::rename(machines.there.join(repo), &there).unwrap();
    commit(&there, "theirs.txt", "made there");
    write(&there, "tune.txt", "half done there");
    let state = |folder: &Path| {
        (
            git(folder, &["rev-parse", "HEAD"]),
            git(folder, &["status", "--porcelain"]),
            git(folder, &["branch", "--show-current"]),
        )
    };
    let before = state(&there);
    let mine = commit(&radio, "tune.txt", "19 MHz\n");
    write(&radio, "tune.txt", "23 MHz\n");

    let (carried, repo, is_new) = machines.carry(true, false);
    assert!(!is_new);
    assert_eq!(repo, "wireless", "it is found by its origin");
    let made = create(&there, "Tune it", &[], Some(&carried), &Cancel::default()).unwrap();
    let worktree = &made.worktree.path;
    assert_eq!(made.worktree.base, mine);
    assert_eq!(git(worktree, &["rev-parse", "HEAD"]), mine);
    assert_eq!(read(worktree, "tune.txt"), "23 MHz\n");
    assert_eq!(git(worktree, &["status", "--porcelain"]), "M tune.txt");
    assert!(!worktree.join("theirs.txt").exists());
    assert_eq!(state(&there), before);
    assert_eq!(read(&there, "tune.txt"), "half done there");
    assert_eq!(refs_of_ours(&there), "", "nothing is left over");
}

#[test]
fn a_worktree_is_not_started_from_a_commit_that_did_not_arrive() {
    let machines = Machines::new();
    let carried = Carried {
        id: ThreadId::generate(),
        commit: "1".repeat(40),
        changes: None,
    };
    let folder = machines.radio();
    let error = create(&folder, "Tune", &[], Some(&carried), &Cancel::default()).unwrap_err();
    assert!(format!("{error:#}").contains("did not arrive"), "{error:#}");
    assert_eq!(
        git(&folder, &["branch", "--format=%(refname:short)"]),
        "main"
    );
}

#[test]
fn another_repository_of_the_same_name_is_not_written_into() {
    let machines = Machines::new();
    let other = machines.there.join("radio");
    fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q", "-b", "main"]);
    git(
        &other,
        &["remote", "add", "origin", "git@github.com:you/radio"],
    );
    commit(&other, "yours.txt", "yours");
    let (_, repo, is_new) = machines.carry(false, false);
    assert!(is_new);
    assert_eq!(repo, "radio-2");
    assert!(!other.join("tune.txt").exists());
}

#[test]
fn without_an_origin_a_repository_is_known_by_its_first_commit() {
    let machines = Machines::new();
    git(&machines.radio(), &["remote", "remove", "origin"]);
    let (_, first, is_new) = machines.carry(false, false);
    assert!(is_new);
    commit(&machines.radio(), "tune.txt", "19 MHz\n");
    let (_, second, is_new) = machines.carry(false, false);
    assert!(!is_new);
    assert_eq!(first, second);
}

#[test]
fn a_shallow_clone_and_a_detached_head_can_go_too() {
    let machines = Machines::new();
    let radio = machines.radio();
    commit(&radio, "tune.txt", "19 MHz\n");
    let tip = commit(&radio, "tune.txt", "21 MHz\n");
    let address = format!("file://{}", radio.display());
    git(
        &machines.here,
        &["clone", "-q", "--depth", "1", &address, "shallow"],
    );
    fs::remove_dir_all(&radio).unwrap();
    fs::rename(machines.here.join("shallow"), &radio).unwrap();
    git(&radio, &["checkout", "-q", "--detach"]);
    let (_, repo, _) = machines.carry(false, false);
    let there = machines.there.join(repo);
    assert_eq!(git(&there, &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&there, &["branch", "--show-current"]), "");
}

#[test]
fn what_is_no_repository_or_has_no_commit_is_refused_by_name() {
    let machines = Machines::new();
    let folder = machines.here.join("notes");
    fs::create_dir(&folder).unwrap();
    let said = |folder: &Path| format!("{:#}", Luggage::of(folder).unwrap_err());
    assert!(said(&folder).contains("notes is not a git repository"));
    git(&folder, &["init", "-q"]);
    assert!(said(&folder).contains("notes cannot be copied"));
}

#[test]
fn a_file_never_lands_outside_the_repository_or_in_gits_own_folder() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("repo");
    fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(folder.path(), root.join("out")).unwrap();
    let file = |path: &str| PackedFile {
        path: path.into(),
        mode: 0o4600,
        bytes: b"x".to_vec(),
    };
    for refused in [
        "../x",
        "/tmp/x",
        ".git/hooks/post-checkout",
        "a/.GIT/config",
        "out/x",
    ] {
        assert!(put_file(&root, &file(refused)).is_err(), "{refused}");
    }
    assert!(!folder.path().join("x").exists());
    put_file(&root, &file("config/.env")).unwrap();
    let mode = fs::metadata(root.join("config/.env"))
        .unwrap()
        .permissions();
    assert_eq!(mode.mode() & 0o7777, 0o600);
}

#[test]
fn an_unpacked_name_or_a_room_cannot_leave_the_base_folder() {
    let machines = Machines::new();
    for refused in ["../radio", "", ".ssh", "a/b", "/tmp/a"] {
        assert!(free_name(&machines.there, refused).is_err(), "{refused:?}");
    }
    let id: ThreadId = serde_json::from_str("\"../../x\"").unwrap();
    assert!(room_for(&machines.there, &id).is_err());
}

#[test]
fn work_comes_back_as_a_branch_and_later_work_moves_it_on() {
    let machines = Machines::new();
    let radio = machines.radio();
    let (carried, repo, _) = {
        machines.carry(false, false);
        machines.carry(false, false)
    };
    let there = machines.there.join(repo);
    let made = create(&there, "Tune it", &[], Some(&carried), &Cancel::default()).unwrap();
    let worktree = made.worktree.path;
    let work = commit(&worktree, "tune.txt", "19 MHz\n");
    write(&worktree, "tune.txt", "not committed");
    let before = git(&radio, &["rev-parse", "HEAD"]);
    assert_eq!(outgoing(&worktree).unwrap().changed, 1);
    assert_eq!(outgoing(&worktree).unwrap().name, "radio");

    let brought = machines.bring_back(&worktree).unwrap();
    assert_eq!(brought.branch, "polar/tune-it");
    assert!(!brought.was_there);
    assert_eq!(git(&radio, &["rev-parse", "polar/tune-it"]), work);
    assert_eq!(git(&radio, &["rev-parse", "HEAD"]), before);
    assert_eq!(git(&radio, &["status", "--porcelain"]), "");
    assert_eq!(refs_of_ours(&radio), "");
    assert!(machines.bring_back(&worktree).unwrap().was_there);

    let more = commit(&worktree, "tune.txt", "21 MHz\n");
    assert_eq!(
        machines.bring_back(&worktree).unwrap().branch,
        "polar/tune-it"
    );
    assert_eq!(git(&radio, &["rev-parse", "polar/tune-it"]), more);
}

#[test]
fn a_branch_with_other_work_or_one_that_is_checked_out_is_never_moved() {
    let machines = Machines::new();
    let radio = machines.radio();
    machines.carry(false, false);
    let there = machines.there.join("radio");
    let made = create(&there, "Tune it", &[], None, &Cancel::default()).unwrap();
    let worktree = made.worktree.path;
    commit(&worktree, "tune.txt", "19 MHz\n");
    git(&radio, &["checkout", "-q", "-b", "polar/tune-it"]);
    let checked_out = git(&radio, &["rev-parse", "HEAD"]);
    assert_eq!(
        machines.bring_back(&worktree).unwrap().branch,
        "polar/tune-it-2"
    );
    assert_eq!(git(&radio, &["rev-parse", "HEAD"]), checked_out);

    let mine = commit(&radio, "mine.txt", "mine");
    git(&radio, &["checkout", "-q", "main"]);
    git(&radio, &["branch", "-D", "polar/tune-it-2"]);
    assert_eq!(
        machines.bring_back(&worktree).unwrap().branch,
        "polar/tune-it-2"
    );
    assert_eq!(git(&radio, &["rev-parse", "polar/tune-it"]), mine);
}

#[test]
fn a_branch_that_a_person_named_comes_back_under_the_machines_name() {
    let machines = Machines::new();
    let radio = machines.radio();
    machines.carry(false, false);
    let there = machines.there.join("radio");
    let work = commit(&there, "tune.txt", "19 MHz\n");
    let main = git(&radio, &["rev-parse", "main"]);
    let brought = machines.bring_back(&there).unwrap();
    assert_eq!(brought.branch, "my-pc/main");
    assert_eq!(git(&radio, &["rev-parse", "my-pc/main"]), work);
    assert_eq!(git(&radio, &["rev-parse", "main"]), main);
}

#[test]
fn work_on_a_repository_that_is_not_here_says_so() {
    let machines = Machines::new();
    machines.carry(false, false);
    fs::remove_dir_all(machines.radio()).unwrap();
    let error = machines.bring_back(&machines.there.join("radio"));
    let error = format!("{:#}", error.unwrap_err());
    assert!(error.contains("no copy of radio"), "{error}");
}

#[test]
fn luggage_says_what_would_go() {
    let machines = Machines::new();
    let radio = machines.radio();
    write(&radio, ".env", "KEY=1");
    std::os::unix::fs::symlink("/etc/passwd", radio.join(".env.link")).unwrap();
    write(&radio, ".worktreeinclude", ".env*\n");
    let luggage = machines.luggage();
    assert_eq!(luggage.included, [PathBuf::from(".env")]);
    assert_eq!(luggage.changed, [PathBuf::from(".worktreeinclude")]);
    assert_eq!(luggage.starts_from(), "main");
    assert_eq!(
        luggage.identity,
        Identity::Origin("github.com/me/radio".into())
    );
    assert!(Source::of(&radio).unwrap().has_changes());
}
