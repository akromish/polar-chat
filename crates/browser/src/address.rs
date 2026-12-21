const SCHEMES: &[&str] = &["http", "https", "file", "about", "data"];
const SEARCH: &str = "https://www.google.com/search?q=";

fn has_known_scheme(input: &str) -> bool {
    input
        .split_once(':')
        .is_some_and(|(scheme, _)| SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()))
}

fn host_of(input: &str) -> &str {
    let authority = input.split(['/', '?', '#']).next().unwrap_or(input);
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(bracketed) = authority.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or(bracketed);
    }
    authority.split(':').next().unwrap_or(authority)
}

fn is_local(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "::1"
        || host == "0.0.0.0"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
}

fn looks_like_host(host: &str) -> bool {
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    is_local(host)
        || host.contains('.')
            && host
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "-.".contains(character))
}

fn search_query(text: &str) -> String {
    let mut query = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b' ' => query.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                query.push(byte as char)
            }
            _ => query.push_str(&format!("%{byte:02X}")),
        }
    }
    query
}

pub fn resolve(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if has_known_scheme(input) {
        return Some(input.to_owned());
    }
    if !input.contains(char::is_whitespace) {
        let host = host_of(input);
        if looks_like_host(host) {
            let scheme = if is_local(host) { "http" } else { "https" };
            return Some(format!("{scheme}://{input}"));
        }
    }
    Some(format!("{SEARCH}{}", search_query(input)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_becomes_an_address() {
        let cases = [
            ("https://example.com/a?b=1", "https://example.com/a?b=1"),
            ("example.com", "https://example.com"),
            ("docs.rs/gpui", "https://docs.rs/gpui"),
            ("localhost:3000", "http://localhost:3000"),
            ("localhost:5173/settings", "http://localhost:5173/settings"),
            ("127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("app.localhost", "http://app.localhost"),
            ("[::1]:4000", "http://[::1]:4000"),
            ("about:blank", "about:blank"),
            ("  example.com  ", "https://example.com"),
        ];
        for (typed, expected) in cases {
            assert_eq!(resolve(typed).as_deref(), Some(expected), "{typed}");
        }
    }

    #[test]
    fn anything_else_is_searched_for() {
        assert_eq!(
            resolve("rust gpui").as_deref(),
            Some("https://www.google.com/search?q=rust+gpui")
        );
        assert_eq!(
            resolve("what is a&b?").as_deref(),
            Some("https://www.google.com/search?q=what+is+a%26b%3F")
        );
        assert_eq!(
            resolve("localhost").as_deref(),
            Some("http://localhost"),
            "a bare localhost is a server, not a search"
        );
        assert_eq!(
            resolve("cargo").as_deref(),
            Some("https://www.google.com/search?q=cargo")
        );
        assert_eq!(resolve("   "), None);
    }
}
