#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub url: Option<String>,
    pub title: Option<String>,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

impl Page {
    pub fn host(&self) -> Option<&str> {
        let url = self.url.as_deref()?;
        let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
        let host = rest.split(['/', '?', '#']).next()?;
        (!host.is_empty()).then_some(host)
    }
}

impl Page {
    pub fn for_chat(&self, selection: &str) -> Option<String> {
        let url = self.url.as_deref()?;
        let name = self.title.as_deref().or(self.host()).unwrap_or(url);
        let name = name.replace('[', "\\[").replace(']', "\\]");
        let link = format!("[{name}]({url})");
        let selection = selection.trim();
        if selection.is_empty() {
            return Some(link);
        }
        let quote = selection
            .lines()
            .map(|line| match line.trim_end() {
                "" => ">".to_owned(),
                line => format!("> {line}"),
            })
            .collect::<Vec<_>>()
            .join("\n");
        Some(format!("From {link}:\n\n{quote}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserEvent {
    Changed,
    Started,
    Failed(String),
    Background(Color),
}

pub fn parse_css_color(text: &str) -> Option<Color> {
    let inner = text.trim().split_once('(')?.1.strip_suffix(')')?;
    let mut channels = inner
        .split([',', ' ', '/'])
        .filter(|part| !part.is_empty())
        .map(|part| part.trim().parse::<f32>().ok());
    let mut channel = || -> Option<u8> { Some(channels.next()??.round().clamp(0., 255.) as u8) };
    let color = Color {
        r: channel()?,
        g: channel()?,
        b: channel()?,
    };
    match channels.next() {
        Some(Some(0.)) => None,
        _ => Some(color),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computed_colors_are_read_and_transparent_ones_are_not() {
        assert_eq!(
            parse_css_color("rgb(253, 246, 227)"),
            Some(Color {
                r: 253,
                g: 246,
                b: 227
            })
        );
        assert_eq!(
            parse_css_color("rgba(32, 64, 96, 0.5)"),
            Some(Color {
                r: 32,
                g: 64,
                b: 96
            })
        );
        assert_eq!(parse_css_color("rgba(0, 0, 0, 0)"), None);
        assert_eq!(parse_css_color("transparent"), None);
    }

    #[test]
    fn a_page_goes_to_the_chat_as_a_link_and_a_quote() {
        let page = Page {
            url: Some("http://localhost:3000/".into()),
            title: Some("Dashboard [beta]".into()),
            ..Page::default()
        };
        assert_eq!(
            page.for_chat("  ").as_deref(),
            Some("[Dashboard \\[beta\\]](http://localhost:3000/)")
        );
        assert_eq!(
            page.for_chat("Total: 3\n\nFailed: 1 ").as_deref(),
            Some(
                "From [Dashboard \\[beta\\]](http://localhost:3000/):\n\n> Total: 3\n>\n> Failed: 1"
            )
        );
        assert_eq!(Page::default().for_chat("text"), None);
    }

    #[test]
    fn a_page_is_named_by_its_host() {
        let page = Page {
            url: Some("http://localhost:3000/settings?tab=1".into()),
            ..Page::default()
        };
        assert_eq!(page.host(), Some("localhost:3000"));
        assert_eq!(Page::default().host(), None);
    }
}
