use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use std::{env, fs, thread};

use anyhow::{Context, Result, bail};
use polar_core::update::{homebrew_name, npm_owns, read_version};
use polar_core::{Channel, Feed, How, Installed, InstalledBy, Prompt, Way};
use serde_json::{Value, json};

const NPM_PACKAGES: [&str; 2] = ["opencode-ai", "@opencode/cli"];

const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);

const TIDY_TIMEOUT: Duration = Duration::from_secs(10);

const SESSION_TITLE: &str = "Polar Code names a chat";

const INLINE_CONFIG: &str = "OPENCODE_CONFIG_CONTENT";

pub(crate) fn complete_args(prompt: &Prompt) -> Vec<String> {
    let asked = format!("{}\n\n{}", prompt.instructions, prompt.text);
    [
        "run",
        "--standalone",
        "--agent",
        "title",
        "--model",
        &prompt.model.model,
        "--archived",
        "--title",
        SESSION_TITLE,
        "--format",
        "json",
        &asked,
    ]
    .map(str::to_owned)
    .to_vec()
}

pub(crate) fn without_tools(inline: Option<&str>) -> String {
    let own = inline.and_then(|text| serde_json::from_str::<Value>(text).ok());
    let mut config = own.filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut within = &mut config;
    for key in ["agent", "title"] {
        if !within[key].is_object() {
            within[key] = json!({});
        }
        within = &mut within[key];
    }
    within["permission"] = json!({ "*": "deny" });
    config.to_string()
}

pub(crate) struct Completion {
    pub session: Option<String>,
    pub reply: Result<String>,
}

pub(crate) fn completion(printed: &str) -> Completion {
    let events: Vec<Value> = printed
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let session = events
        .iter()
        .find_map(|event| event["sessionID"].as_str())
        .map(str::to_owned);
    let refused = events
        .iter()
        .find(|event| event["type"] == "error")
        .map(|event| match event["error"]["message"].as_str() {
            Some(message) => message.to_owned(),
            None => event["error"].to_string(),
        });
    let said: String = events
        .iter()
        .filter(|event| event["type"] == "text")
        .filter_map(|event| event["part"]["text"].as_str())
        .collect();
    let reply = match refused {
        Some(refused) => Err(anyhow::anyhow!("OpenCode could not answer: {refused}")),
        None if said.trim().is_empty() => Err(anyhow::anyhow!("OpenCode answered nothing.")),
        None => Ok(said),
    };
    Completion { session, reply }
}

pub(crate) fn complete(binary: &Path, folder: &Path, prompt: &Prompt) -> Result<String> {
    let inline = env::var(INLINE_CONFIG).ok();
    let mut asking = Command::new(binary);
    asking
        .args(complete_args(prompt))
        .env(INLINE_CONFIG, without_tools(inline.as_deref()))
        .current_dir(folder);
    let printed = printed_by(asking, COMPLETE_TIMEOUT)?;
    let Completion { session, reply } = completion(&printed);
    if let Some(session) = session {
        let mut tidying = Command::new(binary);
        tidying
            .args(["--standalone", "session", "delete", &session])
            .current_dir(folder);
        let _ = printed_by(tidying, TIDY_TIMEOUT);
    }
    reply
}

fn printed_by(mut command: Command, patience: Duration) -> Result<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("starting OpenCode")?;
    let mut stdout = child.stdout.take().context("OpenCode has no stdout")?;
    let (printed_tx, printed) = mpsc::channel();
    thread::spawn(move || {
        let mut all = String::new();
        let _ = stdout.read_to_string(&mut all);
        let _ = printed_tx.send(all);
    });
    let printed = printed.recv_timeout(patience);
    let _ = child.kill();
    let _ = child.wait();
    match printed {
        Ok(printed) => Ok(printed),
        Err(_) => bail!(
            "OpenCode did not finish within {} seconds.",
            patience.as_secs()
        ),
    }
}

pub(crate) fn installed(binary: &Path) -> Result<Option<Installed>> {
    let Some(by) = origin(&fs::canonicalize(binary)?) else {
        return Ok(None);
    };
    let mut command = Command::new(binary);
    command.arg("--version").current_dir(env::temp_dir());
    Ok(read_version(command)?.map(|version| Installed {
        version,
        by,
        channel: Channel::Latest,
    }))
}

pub(crate) fn way(installed: &Installed) -> Option<Way> {
    let first = Feed::json("https://registry.npmjs.org/opencode-ai/latest", "/version");
    let second = Feed::json(
        "https://registry.npmjs.org/@opencode/cli/latest",
        "/version",
    );
    let formula = Feed::json(
        "https://formulae.brew.sh/api/formula/opencode.json",
        "/versions/stable",
    );
    let (feed, command) = match (installed.version.major(), installed.by) {
        (1, InstalledBy::Itself) => (first, "opencode upgrade"),
        (1, InstalledBy::Npm) => (first, "npm install -g opencode-ai@latest"),
        (2, InstalledBy::Itself) => (second, "opencode upgrade"),
        (2, InstalledBy::Npm) => (second, "npm install -g @opencode/cli@latest"),
        (2, InstalledBy::Homebrew) => (formula, "brew upgrade opencode"),
        _ => return None,
    };
    Some(Way {
        feed,
        how: How::ByHand(command),
    })
}

fn origin(real_path: &Path) -> Option<InstalledBy> {
    if NPM_PACKAGES
        .iter()
        .any(|package| npm_owns(real_path, package))
    {
        return Some(InstalledBy::Npm);
    }
    if let Some(name) = homebrew_name(real_path) {
        return (name == "opencode").then_some(InstalledBy::Homebrew);
    }
    real_path
        .ends_with(".opencode/bin/opencode")
        .then_some(InstalledBy::Itself)
}

#[cfg(test)]
mod tests {
    use polar_core::{ModelChoice, Version};

    use super::*;

    fn recorded(fixture: &str) -> (Vec<String>, String) {
        let lines: Vec<Value> = fixture
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let args = lines[0]["line"]["args"].as_array().unwrap().iter();
        let args = args.map(|arg| arg.as_str().unwrap().to_owned()).collect();
        let printed = lines[1..].iter().map(|line| format!("{}\n", line["line"]));
        (args, printed.collect())
    }

    #[test]
    fn a_prompt_is_asked_as_recorded_and_its_reply_is_read() {
        let (args, printed) = recorded(include_str!("../tests/fixtures/complete.jsonl"));
        let prompt = Prompt {
            model: ModelChoice {
                model: "scripted/small".into(),
                effort: None,
            },
            instructions: "Name this chat.".into(),
            text: "<message>\nFix the login bug\n</message>".into(),
        };
        assert_eq!(complete_args(&prompt), args);
        let Completion { session, reply } = completion(&printed);
        assert_eq!(reply.unwrap(), "A title");
        assert!(session.is_some_and(|session| session.starts_with("ses_")));
    }

    #[test]
    fn a_refusal_is_told_in_opencodes_words_and_its_session_is_still_known() {
        let (_, printed) = recorded(include_str!("../tests/fixtures/complete-refused.jsonl"));
        let Completion { session, reply } = completion(&printed);
        let refusal = reply.unwrap_err().to_string();
        assert!(refusal.contains("Model unavailable"), "{refusal}");
        assert!(session.is_some());
        assert!(completion("").reply.is_err(), "silence is no title");
    }

    #[test]
    fn the_title_agent_is_denied_every_tool_and_the_rest_is_kept() {
        let denied = |inline| serde_json::from_str::<Value>(&without_tools(inline)).unwrap();
        let rule = json!({ "*": "deny" });
        assert_eq!(denied(None)["agent"]["title"]["permission"], rule);
        assert_eq!(
            denied(Some("not json"))["agent"]["title"]["permission"],
            rule
        );
        assert_eq!(
            denied(Some(r#"{"agent": 1}"#))["agent"]["title"]["permission"],
            rule
        );
        let own = r#"{"model": "a/b", "agent": {"title": {"model": "a/c"}, "mine": {}}}"#;
        let kept = denied(Some(own));
        assert_eq!(kept["model"], "a/b");
        assert_eq!(kept["agent"]["title"]["model"], "a/c");
        assert!(kept["agent"]["mine"].is_object());
        assert_eq!(kept["agent"]["title"]["permission"], rule);
    }

    #[test]
    fn the_real_path_says_how_it_was_installed() {
        let origin = |path| origin(Path::new(path));
        assert_eq!(
            origin("/u/.opencode/bin/opencode"),
            Some(InstalledBy::Itself)
        );
        assert_eq!(
            origin("/opt/homebrew/lib/node_modules/opencode-ai/bin/opencode"),
            Some(InstalledBy::Npm)
        );
        assert_eq!(
            origin("/opt/homebrew/Cellar/opencode/2.5.1/bin/opencode"),
            Some(InstalledBy::Homebrew)
        );
        assert_eq!(origin("/u/bin/opencode"), None);
    }

    #[test]
    fn it_stays_on_its_major_version() {
        let feed = |major| {
            let installed = Installed {
                version: Version::new(major, 0, 0),
                by: InstalledBy::Npm,
                channel: Channel::Latest,
            };
            way(&installed).map(|way| way.feed.url)
        };
        assert!(feed(1).unwrap().contains("opencode-ai"));
        assert!(feed(2).unwrap().contains("@opencode/cli"));
        assert_eq!(feed(3), None);
    }
}
