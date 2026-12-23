use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use polar_core::{Harness, How, InstalledBy, Version};
use polar_harness_claude::ClaudeHarness;

fn install(home: &Path, version: &str, recorded: &str, updates_to: &str) -> PathBuf {
    let versions = home.join(".local/share/claude/versions");
    let launcher = home.join(".local/bin/claude");
    fs::create_dir_all(&versions).unwrap();
    fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    for name in [version, updates_to] {
        let (file, next) = (versions.join(name), versions.join(updates_to));
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo '{name} (Claude Code)' ;;\n\
             update) cat '{}/tests/fixtures/{recorded}.txt'; ln -sfn '{}' '{}' ;;\nesac\n",
            env!("CARGO_MANIFEST_DIR"),
            next.display(),
            launcher.display(),
        );
        fs::write(&file, script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink(versions.join(version), &launcher).unwrap();
    launcher
}

#[test]
fn its_own_install_is_updated_by_its_own_command() {
    let home = tempfile::tempdir().unwrap();
    let launcher = install(home.path(), "2.1.352", "update", "2.1.357");
    let harness = ClaudeHarness::new(Some(launcher));

    let installed = harness.installed().unwrap().unwrap();
    assert_eq!(installed.version, Version::new(2, 1, 352));
    assert_eq!(installed.by, InstalledBy::Itself);
    let way = harness.way_to_update(&installed).unwrap();
    assert_eq!(way.how, How::ByTheApp);

    let latest = Version::new(2, 1, 357);
    assert_eq!(harness.update(latest).unwrap(), latest);
    assert_eq!(harness.installed().unwrap().unwrap().version, latest);
}

#[test]
fn an_update_that_changes_nothing_says_what_the_cli_said() {
    let home = tempfile::tempdir().unwrap();
    let launcher = install(home.path(), "2.1.352", "update-offline", "2.1.352");
    let harness = ClaudeHarness::new(Some(launcher));
    let problem = harness.update(Version::new(2, 1, 357)).unwrap_err();
    let problem = problem.to_string();
    assert!(problem.contains("still 2.1.352"), "{problem}");
    assert!(problem.contains("Failed to fetch version"), "{problem}");
}
