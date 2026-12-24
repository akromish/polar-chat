use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const DEEPEST_INCLUDE: usize = 16;
const ONLY_FOR_GIT: &str = "git";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHost {
    pub alias: String,
    pub address: Option<String>,
}

pub fn known_hosts() -> Vec<KnownHost> {
    dirs::home_dir().map_or_else(Vec::new, |home| hosts_of(&home))
}

pub fn hosts_of(home: &Path) -> Vec<KnownHost> {
    let mut reading = Reading {
        home,
        blocks: Vec::new(),
    };
    reading.read(&home.join(".ssh/config"), 0);
    let mut seen = HashSet::new();
    reading
        .blocks
        .iter()
        .filter(|block| block.user.as_deref() != Some(ONLY_FOR_GIT))
        .flat_map(|block| {
            block.aliases.iter().map(|alias| KnownHost {
                alias: alias.clone(),
                address: block.address.clone().filter(|address| address != alias),
            })
        })
        .filter(|host| seen.insert(host.alias.clone()))
        .collect()
}

#[derive(Default)]
struct Block {
    aliases: Vec<String>,
    address: Option<String>,
    user: Option<String>,
}

struct Reading<'a> {
    home: &'a Path,
    blocks: Vec<Block>,
}

impl Reading<'_> {
    fn read(&mut self, file: &Path, depth: usize) {
        let Ok(text) = fs::read_to_string(file) else {
            return;
        };
        let mut current = None;
        for line in text.lines() {
            let mut words = words_of(line).into_iter();
            let Some(keyword) = words.next() else {
                continue;
            };
            match keyword.to_ascii_lowercase().as_str() {
                "host" => {
                    self.blocks.push(Block {
                        aliases: words.filter(|name| is_one_machine(name)).collect(),
                        ..Block::default()
                    });
                    current = Some(self.blocks.len() - 1);
                }
                "match" => current = None,
                "include" if depth < DEEPEST_INCLUDE => {
                    let paths: Vec<PathBuf> =
                        words.flat_map(|pattern| self.included(&pattern)).collect();
                    for path in paths {
                        self.read(&path, depth + 1);
                    }
                }
                "hostname" => {
                    if let Some(block) = current.and_then(|at| self.blocks.get_mut(at)) {
                        block.address = block.address.take().or_else(|| words.next());
                    }
                }
                "user" => {
                    if let Some(block) = current.and_then(|at| self.blocks.get_mut(at)) {
                        block.user = block.user.take().or_else(|| words.next());
                    }
                }
                _ => {}
            }
        }
    }

    fn included(&self, pattern: &str) -> Vec<PathBuf> {
        let path = match pattern.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.home.join(".ssh").join(pattern),
        };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Vec::new();
        };
        let name = name.to_string_lossy();
        if !name.contains(['*', '?']) {
            return vec![path.clone()];
        }
        let mut found: Vec<PathBuf> = fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                (name.starts_with('.') || !file.starts_with('.')) && fits(&name, &file)
            })
            .map(|entry| entry.path())
            .collect();
        found.sort();
        found
    }
}

fn is_one_machine(name: &str) -> bool {
    !name.contains(['*', '?', '!']) && !name.starts_with('-')
}

fn fits(pattern: &str, name: &str) -> bool {
    let mut rest = name.chars();
    let mut pattern = pattern.chars();
    match pattern.next() {
        None => name.is_empty(),
        Some('*') => {
            let pattern = pattern.as_str();
            let mut ends = name.char_indices().map(|(at, _)| at).chain([name.len()]);
            ends.any(|at| fits(pattern, &name[at..]))
        }
        Some(wanted) => match rest.next() {
            Some(letter) if wanted == '?' || wanted == letter => {
                fits(pattern.as_str(), rest.as_str())
            }
            _ => false,
        },
    }
}

fn words_of(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut began = false;
    for letter in line.chars() {
        match letter {
            '"' => {
                quoted = !quoted;
                began = true;
            }
            '#' if !quoted && !began => break,
            _ if !quoted && (letter.is_whitespace() || (letter == '=' && words.is_empty())) => {
                if began {
                    words.push(std::mem::take(&mut word));
                }
                began = false;
            }
            _ => {
                word.push(letter);
                began = true;
            }
        }
    }
    if began {
        words.push(word);
    }
    if words.get(1).is_some_and(|second| second == "=") {
        words.remove(1);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(files: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
        let home = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = home.path().join(".ssh").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let hosts = hosts_of(home.path()).into_iter();
        hosts.map(|host| (host.alias, host.address)).collect()
    }

    fn named(alias: &str, address: Option<&str>) -> (String, Option<String>) {
        (alias.into(), address.map(str::to_owned))
    }

    #[test]
    fn single_machines_are_listed_and_patterns_and_git_servers_are_not() {
        let config = "\
# my machines
Host pc attic
  HostName = pc.local
  User me
Host *.work !bad -oProxyCommand=evil
  HostName x
Host github.com
  User git
host=\"the shed\"
Match host pc
  HostName other
Host pc
  HostName second
Host nas
  hostname nas";
        assert_eq!(
            hosts(&[("config", config)]),
            [
                named("pc", Some("pc.local")),
                named("attic", Some("pc.local")),
                named("the shed", None),
                named("nas", None),
            ]
        );
    }

    #[test]
    fn included_files_are_read_in_order_and_a_circle_ends() {
        let found = hosts(&[
            (
                "config",
                "Include conf.d/*.conf\nInclude ~/.ssh/more\nHost last",
            ),
            ("conf.d/b.conf", "Host b"),
            ("conf.d/a.conf", "Host a"),
            ("conf.d/.hidden.conf", "Host hidden"),
            ("conf.d/notes.txt", "Host notes"),
            ("more", "Host more\nInclude config"),
        ]);
        let names: Vec<_> = found.into_iter().map(|(alias, _)| alias).collect();
        assert_eq!(names, ["a", "b", "more", "last"]);
    }

    #[test]
    fn no_config_is_no_hosts() {
        assert_eq!(hosts(&[]), []);
    }
}
