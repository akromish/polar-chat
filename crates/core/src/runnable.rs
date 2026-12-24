const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "shell", "fish"];
const SESSIONS: [&str; 4] = ["console", "terminal", "shellsession", "shell-session"];
const PROMPTS: [&str; 2] = ["$ ", "% "];

pub fn runnable(language: &str, code: &str) -> Option<String> {
    let language = language.split([' ', ',', '{']).next()?.to_lowercase();
    let is_session = SESSIONS.contains(&language.as_str());
    if !is_session && !SHELLS.contains(&language.as_str()) || code.contains(hides_something) {
        return None;
    }
    let commands = match typed_at_a_prompt(code) {
        Some(typed) => typed,
        None if is_session => return None,
        None => code.to_owned(),
    };
    let commands = match commands.contains("<<") {
        true => commands,
        false => without_comments(&commands).replace('\t', " "),
    };
    let kept: Vec<&str> = commands.lines().map(str::trim_end).collect();
    let command = kept.join("\n").trim_matches('\n').to_owned();
    (!command.trim().is_empty()).then_some(command)
}

fn hides_something(letter: char) -> bool {
    let is_invisible = matches!(
        letter,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
    );
    is_invisible || (letter.is_control() && !matches!(letter, '\n' | '\t'))
}

fn typed_at_a_prompt(code: &str) -> Option<String> {
    let after_prompt = |line: &str| {
        let line = line.trim_start();
        PROMPTS
            .iter()
            .find_map(|prompt| line.strip_prefix(prompt))
            .map(str::to_owned)
    };
    let first = code.lines().find(|line| !line.trim().is_empty())?;
    after_prompt(first)?;
    let mut typed: Vec<String> = Vec::new();
    let mut goes_on = false;
    for line in code.lines() {
        let command = match goes_on {
            true => Some(line.strip_prefix("> ").unwrap_or(line).to_owned()),
            false => after_prompt(line),
        };
        if let Some(command) = command {
            goes_on = command.ends_with('\\');
            typed.push(command);
        }
    }
    Some(typed.join("\n"))
}

fn without_comments(code: &str) -> String {
    let mut kept = String::with_capacity(code.len());
    let mut quote = None;
    let mut letters = code.chars().peekable();
    let mut starts_a_word = true;
    while let Some(letter) = letters.next() {
        match (quote, letter) {
            (None | Some('"'), '\\') => {
                kept.push(letter);
                kept.extend(letters.next());
                starts_a_word = false;
                continue;
            }
            (None, '#') if starts_a_word => {
                while letters.next_if(|letter| *letter != '\n').is_some() {}
                continue;
            }
            (None, '\'' | '"' | '`') => quote = Some(letter),
            (Some(open), _) if open == letter => quote = None,
            _ => {}
        }
        starts_a_word = quote.is_none() && (letter.is_whitespace() || ";&|(".contains(letter));
        kept.push(letter);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(language: &str, code: &str) -> Option<String> {
        runnable(language, code)
    }

    #[test]
    fn only_a_shell_command_can_be_run() {
        assert_eq!(run("bash", "ls -la\n").as_deref(), Some("ls -la"));
        assert_eq!(run("Zsh title=x", "pwd").as_deref(), Some("pwd"));
        for language in ["", "rust", "text", "json"] {
            assert_eq!(run(language, "ls"), None, "{language}");
        }
        assert_eq!(run("sh", " \n\n"), None);
        assert_eq!(run("sh", "# only a remark"), None);
    }

    #[test]
    fn a_session_runs_what_was_typed_and_not_what_was_answered() {
        let session = "$ cargo test \\\n>   --workspace\nok. 12 passed\n\n$ git push\nDone\n";
        let typed = "cargo test \\\n  --workspace\ngit push";
        assert_eq!(run("console", session).as_deref(), Some(typed));
        assert_eq!(run("bash", "$ ls").as_deref(), Some("ls"));
        assert_eq!(run("console", "ok. 12 passed"), None);
    }

    #[test]
    fn remarks_are_left_out_because_zsh_would_run_them() {
        let code = "# Build it\ncargo build # slowly\n\necho '# kept' \"a # b\" x#y \\# ${#a}\n";
        let kept = "cargo build\n\necho '# kept' \"a # b\" x#y \\# ${#a}";
        assert_eq!(run("sh", code).as_deref(), Some(kept));
        let file = "cat > a.md <<EOF\n# Title\n\tindented\nEOF";
        assert_eq!(run("sh", file).as_deref(), Some(file));
    }

    #[test]
    fn a_command_that_hides_something_is_not_offered() {
        for code in [
            "ls\u{1b}[8m; rm x",
            "ls\r rm x",
            "echo \u{202e}abc",
            "ec\u{200b}ho",
        ] {
            assert_eq!(run("sh", code), None, "{code:?}");
        }
        assert_eq!(run("sh", "echo\tä").as_deref(), Some("echo ä"));
    }
}
